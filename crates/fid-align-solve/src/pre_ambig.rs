//! Prealignment hints and ambiguity reporting. Spec node `ALN.PRE.AMBIG`
//! (REQ-ALN.PRE.AMBIG-001..006, REQ-ALN.PRE-003).
//!
//! [`filter_candidates`] sits between the global search (`ALN.PRE.GLOBAL`) and the alignment
//! element: it validates the user hints, removes the candidates that violate them, merges
//! candidates that differ only by a declared symmetry, ranks the rest and says whether the
//! result is `unique`, `ambiguous` or `chosen_by_user`, so the system never picks a pose
//! silently. It is a pure R1 function (no I/O, no registry command), D0, KNP-1: no FMA, the
//! square root and `atan2` only through `fid-num`, `total_cmp`/`total_max` for every
//! floating-point order, no hash containers, no panics, a NaN is always an error.
//!
//! # Conventions
//!
//! - A candidate pose maps measured coordinates to reference coordinates:
//!   `x_ref = R x_meas + t`, metres and radians.
//! - The up hint `d` and the allowed rotation axes are directions in the reference frame. The
//!   up deviation of a candidate is the angle between `d` and `R d` (the angle is the same in
//!   both frames because `R` preserves angles). Interpretation: provisional `[unverified]`
//!   (D-045): the leaf says "up-direction deviation" without defining it; this reading and the
//!   allowed-axes measure of rule 4 await review against `ALN.PRE.CORPUS`.
//! - A symmetry is declared in the reference frame: `n`-fold rotational about the line
//!   through `point` along `axis`, or a mirror plane through `point` with normal `normal`.
//!   Operation `k` of an `n`-fold symmetry is `S_k`, the rotation by `2 pi k / n` about that
//!   line (`S_0` the identity); the pose `S_k ∘ P` fits a symmetric reference as well as `P`.
//! - The pose distance of `P` and `Q` is the pair (translation, rotation): the distance
//!   between the measured-frame images `P^-1(c)` and `Q^-1(c)` of the reference bounding-box
//!   centre `c` ([`AmbigOptions::reference_centre`]), and the rotation angle of
//!   `R_Q R_P^T`. Two poses are *within* the pose tolerances when the translation is at most
//!   [`AmbigOptions::pose_translation_tol`] and the rotation at most
//!   [`AmbigOptions::pose_rotation_tol`] (REQ-002); they *differ* when either is larger
//!   (REQ-004).
//! - Indices: `index` is the position of a candidate in the input slice; `rank` the position
//!   in the ranked list [`AmbigOutcome::ranked`]. `candidate_index` is a rank (0 = best).
//!
//! # Rules (pinned, in this order; the first failure wins)
//!
//! 1. Hints ([`validate_hints`]), field by field in declaration order, each failure
//!    `invalid_hints{field, reason}`: `up.direction` finite (`not_finite`) and not zero
//!    (`zero_length`); `up.tolerance` finite and in `[0, pi]` (`out_of_range`);
//!    `symmetry.order` at least 2 (`order_below_two`) and at most [`MAX_SYMMETRY_ORDER`]
//!    (`order_too_large`); `symmetry.axis` (or `symmetry.normal`) finite and not zero;
//!    `symmetry.point` finite; `roi` not empty (`empty`) and without a repeated index
//!    (`duplicate_index`). A NaN or infinity in a hint is a malformed hint, so it is
//!    `invalid_hints{.., not_finite}`.
//! 2. Candidates, two passes in input order: a NaN or infinite `score` or `inlier_fraction` is
//!    `nan_input{index, field}` (pass 1, so it is never displaced by pass 2); then an
//!    `inlier_fraction` outside `[0, 1]` is `invalid_candidate{index, inlier_fraction}`. Poses
//!    are [`Rigid`] values, finite and proper by construction.
//! 3. Options: `reference_centre` finite (`not_finite`); `score_rel_tol` in `[0, 1]`,
//!    `pose_translation_tol` at least 0, `pose_rotation_tol` and `axis_tol` in `[0, pi]`,
//!    each finite (`invalid_options{field, not_finite | out_of_range}`).
//! 4. Hint filter (REQ-001), per candidate in input order: the up check, then the axes check;
//!    the first that fails removes the candidate with its reason, the computed value and the
//!    effective tolerance ([`Removal`]). A check fails when its value is strictly above the
//!    effective tolerance `total_max(tolerance, ANGLE_FLOOR)`.
//!    - Up: `d` prescaled (below) to `d'`, `r = R d'` (`mat_vec`), `c = d' x r` with
//!      `c0 = d1 r2 - d2 r1`, `c1 = d2 r0 - d0 r2`, `c2 = d0 r1 - d1 r0`,
//!      `s = sqrt((c0 c0 + c1 c1) + c2 c2)`, `co = (d0 r0 + d1 r1) + d2 r2`, value
//!      `atan2(s, co)` in `[0, pi]`.
//!    - Axes (interpretation: provisional `[unverified]`, D-045): the value is the swing
//!      angle of `R` away from the rotations about the allowed axes,
//!      `2 atan2(sqrt(na2), sqrt(aw2))`, with the canonical quaternion `(qw, x, y, z)` of `R`
//!      (`fid_geo_frame::Quaternion::from_matrix`, Shepperd), `aw2 = qw qw` plus the squares
//!      of the allowed components and `na2 = 0` plus the squares of the non-allowed
//!      components, each added in the order x, y, z. It does not depend on how far the
//!      candidate turns about the allowed axes (a half turn about Z tilted by `e` about X has
//!      value `e` for the allowed set {Z}). With no axis allowed it is the full rotation
//!      angle; with all three allowed it is `0`. No hint means no check of that kind.
//! 5. No survivor: `no_candidate_matches_hints{candidates, removed}` (also for an empty
//!    input, with `candidates = 0`).
//! 6. Rank (REQ-003): scores are read with `-0.0` as `+0.0`; survivors sorted by score
//!    descending (`total_cmp`), ties by the canonical pose bytes ascending (the 12 entries
//!    `R` row-major then `t`, each as the big-endian IEEE-754 bits of the value with `-0.0`
//!    as `+0.0`, the same 16-hex-digit spellings as the canonical JSON), then by input index.
//!    Every adjacent pair of equal scores is reported as a [`Tie`], broken by `pose_bytes`
//!    or, for byte-identical poses, `input_index`.
//! 7. Symmetry merge (REQ-002), only when a symmetry is declared: more than
//!    [`MAX_SYMMETRY_CANDIDATES`] survivors is `too_many_candidates` (the merge compares
//!    pairs). Survivors are taken in rank order; each is compared, for every already kept
//!    candidate in rank order and every operation `k` in order, as `S_k ∘ P_i` against
//!    `P_j`; the first pair within the pose tolerances merges it into that kept, better-ranked
//!    candidate ([`Merge`]); otherwise it is kept. A rotational symmetry of order `n` has the
//!    `n` operations `S_0..S_{n-1}`. A mirror plane is a reflection: a reflection composed
//!    with a proper pose is improper and can never be within any rotation tolerance of a
//!    proper candidate, so only its identity element is compared (one operation): it merges
//!    only candidates within the pose tolerances of each other. The outcome reports the
//!    number of operations compared.
//! 8. `candidate_index` (REQ-005): a rank at or beyond the ranked list length is
//!    `candidate_out_of_range{index, count}`.
//! 9. Ambiguity (REQ-004): with `best` the rank-0 score, a ranked candidate `j >= 1` is a
//!    contender when `gap = best - s_j` is at most the score tolerance
//!    `total_max(total_max(score_rel_tol |best|, SCORE_REL_FLOOR |best|), SCORE_ABS_FLOOR)`
//!    and its pose differs from the best one (not within the pose tolerances, identity
//!    operation). The outcome is `chosen_by_user` when `candidate_index` is given (selected:
//!    that rank), else `ambiguous` when there is a contender (selected: rank 0 and every
//!    contender, in rank order), else `unique` (selected: rank 0). Contenders are listed
//!    for a user choice too.
//!
//! # Pose comparison (pinned)
//!
//! Translations are first scaled exactly: with `E` the largest biased exponent among
//! `c`, the symmetry point and every survivor's `t`, all of them are multiplied by
//! `2^-sigma`, `sigma = max(0, E - 1523)`, so every magnitude is below `2^501` and nothing
//! below can overflow; tolerances and floors are compared in the same scaled unit, and the
//! reported translation is scaled back. For candidate `i` and operation `k`:
//! `W = S_k R_i` (`mat_mul`, `W = R_i` for `k = 0`), `u = c` for `k = 0`, else
//! `u = S_k^T (c - p) + p` (`mat_t_vec`, componentwise subtraction and addition), and the
//! centre image `m = R_i^T (u - t_i)` (`mat_t_vec`). Against candidate `j` (identity):
//! translation `norm3(m_i - m_j)`, rotation: `M = R_j W^T` (`mat_mul`, `transpose`),
//! `a = (M21 - M12, M02 - M20, M10 - M01)`, `sn = 0.5 sqrt((a0 a0 + a1 a1) + a2 a2)`,
//! `cs = 0.5 (((M00 + M11) + M22) - 1)`, angle `atan2(sn, cs)` in `[0, pi]` (for a rotation
//! `sn = sin theta`, `cs = cos theta`). The effective tolerances are
//! `total_max(total_max(tol, TRANSLATION_FLOOR_REL * scale), TRANSLATION_FLOOR_ABS)` with
//! `scale = ((|c| + 2 |p|) + |t_i|) + |t_j|` (max norms, `|p| = 0` without a symmetry) and
//! `total_max(pose_rotation_tol, ANGLE_FLOOR)`.
//!
//! `norm3(e)`: `0` for a zero vector; else `e` is prescaled to `e'` with exponent `k`, and
//! the result is `sqrt((e0' e0' + e1' e1') + e2' e2')` multiplied by `2^-k`.
//!
//! Prescaling a non-zero vector: with `E` the largest biased exponent of its entries, when
//! `E = 0` (every entry subnormal) all entries are first multiplied by `2^54` and `E`
//! recomputed; then all entries are multiplied by `2^(1023 - E)`, so the largest lies in
//! `[1, 2)`. A multiplication by `2^k` outside `[2^-1022, 2^1023]` is done as two
//! multiplications, by `2^1023` (or `2^-1022`) first. The rotation-angle formula deviates
//! from the leaf Design's `acos` of the clamped trace: `atan2` of the axial and trace parts
//! is the same angle for a rotation but keeps full accuracy near `0` and `pi`, where `acos`
//! loses half the digits.
//!
//! # Accuracy and floors
//!
//! With `u = 2^-53`, a rounding count (each operation at most `u` relative) gives: the up
//! deviation within about `25 u` of the exact angle between `d` and `R d` (prescaling is
//! exact; `R d'` and the cross product carry at most about `15 u` relative to `|d'| |R d'|`
//! per component, `atan2` at most 1 ulp of a value `<= pi`); the pose-comparison rotation
//! within about `80 u` of the exact angle of `R_j (S_k R_i)^T` with the exact symmetry
//! operation; the translation within about `100 u * scale` of the exact distance. The
//! fixture oracle `fixtures/aln/pre/make_ambig_fixtures.py` checks these three bounds, and
//! the allowed-axes swing within `64 u` of the swing of the exact matrix's quaternion, on
//! every value its cases compute (identity, half- and quarter-turn operations).
//! [`ANGLE_FLOOR`] `= 2^-44 = 512 u` and [`TRANSLATION_FLOOR_REL`] `= 2^-44` lie well above
//! them, so a tolerance of `0` means "equal up to rounding": two poses that agree up to this
//! function's rounding are never declared different. [`SCORE_REL_FLOOR`] `= 4 u` covers the
//! one rounding of `gap` and of `score_rel_tol |best|`; [`SCORE_ABS_FLOOR`] and
//! [`TRANSLATION_FLOOR_ABS`] `= 2^-1072` cover subnormal results. These are rounding floors
//! of this function's own arithmetic; the inputs (scores, poses) are taken as exact. Near a
//! non-zero tolerance a decision still follows the computed values.
//!
//! # Claims
//!
//! The scores and poses are claimed by the search that produced them; this function neither
//! measures nor validates them. `unique` means only that no other surviving candidate scored
//! within the tolerance at a distinct pose; it is not a verified alignment. The default
//! tolerances (2 %, 1 mm, 1 degree, 1e-6 rad) are project choices `[unverified]`, to be tuned
//! on `ALN.PRE.CORPUS`.

use core::cmp::Ordering;
use core::fmt;

use fid_geo_frame::xform::{mat_mul, mat_t_vec, mat_vec, transpose, IDENTITY};
use fid_geo_frame::{AxisAngle, Matrix3, Quaternion, Rigid, XformError};
use fid_kci::kci::json::{to_canonical, Json};
use fid_num::NumError;

/// `schema` member of the outcome's canonical JSON.
pub const AMBIG_SCHEMA: &str = "fid.prealign-ambig/1";
/// Default relative score tolerance of the ambiguity rule (REQ-004, 2 %) `[unverified]`.
pub const DEFAULT_SCORE_REL_TOL: f64 = 0.02;
/// Default translation tolerance of the pose distance, metres (REQ-002/004, 1 mm)
/// `[unverified]`.
pub const DEFAULT_POSE_TRANSLATION_TOL: f64 = 1e-3;
/// Default rotation tolerance of the pose distance, radians (REQ-002/004, 1 degree)
/// `[unverified]`.
pub const DEFAULT_POSE_ROTATION_TOL: f64 = core::f64::consts::PI / 180.0;
/// Default tolerance of the rotation about non-allowed axes, radians (REQ-001, 1e-6 rad)
/// `[unverified]`.
pub const DEFAULT_AXIS_TOL: f64 = 1e-6;
/// Most survivors the symmetry merge compares (it is quadratic in this count) `[unverified]`.
pub const MAX_SYMMETRY_CANDIDATES: usize = 64;
/// Largest accepted rotational symmetry order `[unverified]`.
pub const MAX_SYMMETRY_ORDER: u32 = 360;
/// Rounding floor of every angle tolerance: `2^-44` rad.
pub const ANGLE_FLOOR: f64 = 1.0 / 17_592_186_044_416.0;
/// Relative rounding floor of the translation tolerance: `2^-44` times the comparison scale.
pub const TRANSLATION_FLOOR_REL: f64 = 1.0 / 17_592_186_044_416.0;
/// Absolute rounding floor of the translation tolerance: `2^-1072` (scaled unit).
pub const TRANSLATION_FLOOR_ABS: f64 = f64::MIN_POSITIVE / 1_125_899_906_842_624.0;
/// Relative rounding floor of the score tolerance: `4 u = 2^-51` times `|best|`.
pub const SCORE_REL_FLOOR: f64 = f64::EPSILON * 2.0;
/// Absolute rounding floor of the score tolerance: `2^-1072`.
pub const SCORE_ABS_FLOOR: f64 = f64::MIN_POSITIVE / 1_125_899_906_842_624.0;

/// Translations above `2^(1523 - 1023) = 2^500` are scaled down before comparison.
const SCALE_EXP_LIMIT: i32 = 1523;

/// One pose hypothesis from the global search.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Candidate {
    /// Measured-to-reference rigid transform.
    pub pose: Rigid,
    /// Score, higher is better (the inlier fraction for `ALN.PRE.GLOBAL.SCORE`).
    pub score: f64,
    /// Fraction of measured samples near the reference, in `[0, 1]`.
    pub inlier_fraction: f64,
}

/// Up-direction hint: the reference direction that must stay up, and the largest accepted
/// angle between `direction` and `R direction`, radians.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UpHint {
    /// Up direction in the reference frame (any non-zero length).
    pub direction: [f64; 3],
    /// Angular tolerance, radians, in `[0, pi]`.
    pub tolerance: f64,
}

/// The reference-frame axes about which a candidate may rotate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AxisSet {
    /// Rotation about X allowed.
    pub x: bool,
    /// Rotation about Y allowed.
    pub y: bool,
    /// Rotation about Z allowed.
    pub z: bool,
}

/// A declared symmetry of the reference part.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Symmetry {
    /// `order`-fold rotational symmetry about the line through `point` along `axis`.
    Rotational {
        /// Number of equivalent orientations, at least 2.
        order: u32,
        /// Axis direction (any non-zero length).
        axis: [f64; 3],
        /// A point on the axis, metres.
        point: [f64; 3],
    },
    /// Mirror-plane symmetry through `point` with normal `normal`.
    Mirror {
        /// Plane normal (any non-zero length).
        normal: [f64; 3],
        /// A point on the plane, metres.
        point: [f64; 3],
    },
}

/// User hints for prealignment.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PrealignHints {
    /// Up direction and its tolerance.
    pub up: Option<UpHint>,
    /// Allowed rotation axes; `None` allows every rotation.
    pub allowed_rotation_axes: Option<AxisSet>,
    /// Declared symmetry.
    pub symmetry: Option<Symmetry>,
    /// Region of interest: indices into the measured points (applied by `ALN.PRE.GLOBAL`).
    pub roi: Option<Vec<u64>>,
}

/// Tolerances and the user choice. Build with [`AmbigOptions::new`] for the defaults.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AmbigOptions {
    /// Centre of the reference bounding box, metres (where pose translations are compared).
    pub reference_centre: [f64; 3],
    /// Relative score tolerance of the ambiguity rule, in `[0, 1]`.
    pub score_rel_tol: f64,
    /// Translation tolerance of the pose distance, metres, at least 0.
    pub pose_translation_tol: f64,
    /// Rotation tolerance of the pose distance, radians, in `[0, pi]`.
    pub pose_rotation_tol: f64,
    /// Tolerance of the rotation about non-allowed axes, radians, in `[0, pi]`.
    pub axis_tol: f64,
    /// The rank the user chose, if any.
    pub candidate_index: Option<usize>,
}

impl AmbigOptions {
    /// The default tolerances for a reference whose bounding-box centre is `reference_centre`.
    pub const fn new(reference_centre: [f64; 3]) -> AmbigOptions {
        AmbigOptions {
            reference_centre,
            score_rel_tol: DEFAULT_SCORE_REL_TOL,
            pose_translation_tol: DEFAULT_POSE_TRANSLATION_TOL,
            pose_rotation_tol: DEFAULT_POSE_ROTATION_TOL,
            axis_tol: DEFAULT_AXIS_TOL,
            candidate_index: None,
        }
    }
}

/// Why a hint or an option is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputReason {
    /// `not_finite`: NaN or an infinity.
    NotFinite,
    /// `zero_length`: a zero direction vector.
    ZeroLength,
    /// `out_of_range`: outside the documented range.
    OutOfRange,
    /// `empty`: an empty region of interest.
    Empty,
    /// `duplicate_index`: a region-of-interest index appears twice.
    DuplicateIndex,
    /// `order_below_two`: a symmetry order below 2.
    OrderBelowTwo,
    /// `order_too_large`: a symmetry order above [`MAX_SYMMETRY_ORDER`].
    OrderTooLarge,
}

impl InputReason {
    /// Stable code.
    pub const fn code(self) -> &'static str {
        match self {
            InputReason::NotFinite => "not_finite",
            InputReason::ZeroLength => "zero_length",
            InputReason::OutOfRange => "out_of_range",
            InputReason::Empty => "empty",
            InputReason::DuplicateIndex => "duplicate_index",
            InputReason::OrderBelowTwo => "order_below_two",
            InputReason::OrderTooLarge => "order_too_large",
        }
    }
}

/// Errors of [`validate_hints`] and [`filter_candidates`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AmbigError {
    /// `invalid_hints`: a malformed hint (REQ-006).
    InvalidHints { field: &'static str, reason: InputReason },
    /// `nan_input`: a candidate's score or inlier fraction is NaN or infinite.
    NanInput { index: usize, field: &'static str },
    /// `invalid_candidate`: a candidate's inlier fraction is outside `[0, 1]`.
    InvalidCandidate { index: usize, field: &'static str },
    /// `invalid_options`: an option is not finite or outside its range.
    InvalidOptions { field: &'static str, reason: InputReason },
    /// `no_candidate_matches_hints`: no candidate survives the hints (REQ-006).
    NoCandidateMatchesHints { candidates: usize, removed: usize },
    /// `too_many_candidates`: more survivors than the symmetry merge compares.
    TooManyCandidates { count: usize, max: usize },
    /// `candidate_out_of_range`: `candidate_index` is not a rank of the list (REQ-005).
    CandidateOutOfRange { index: usize, count: usize },
    /// `numeric`: a `fid-num` function failed (unreachable for validated inputs).
    Numeric(NumError),
    /// `frame`: a `fid-geo-frame` conversion failed (unreachable for validated inputs).
    Frame(XformError),
    /// `internal`: the canonical JSON writer failed (unreachable: fixed keys).
    Internal { reason: &'static str },
}

impl AmbigError {
    /// Stable code.
    pub const fn code(&self) -> &'static str {
        match self {
            AmbigError::InvalidHints { .. } => "invalid_hints",
            AmbigError::NanInput { .. } => "nan_input",
            AmbigError::InvalidCandidate { .. } => "invalid_candidate",
            AmbigError::InvalidOptions { .. } => "invalid_options",
            AmbigError::NoCandidateMatchesHints { .. } => "no_candidate_matches_hints",
            AmbigError::TooManyCandidates { .. } => "too_many_candidates",
            AmbigError::CandidateOutOfRange { .. } => "candidate_out_of_range",
            AmbigError::Numeric(_) => "numeric",
            AmbigError::Frame(_) => "frame",
            AmbigError::Internal { .. } => "internal",
        }
    }
}

impl fmt::Display for AmbigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AmbigError::InvalidHints { field, reason } => write!(f, "invalid_hints{{{field}: {}}}", reason.code()),
            AmbigError::NanInput { index, field } => write!(f, "nan_input{{candidate {index}: {field}}}"),
            AmbigError::InvalidCandidate { index, field } => {
                write!(f, "invalid_candidate{{candidate {index}: {field}}}")
            }
            AmbigError::InvalidOptions { field, reason } => {
                write!(f, "invalid_options{{{field}: {}}}", reason.code())
            }
            AmbigError::NoCandidateMatchesHints { candidates, removed } => {
                write!(f, "no_candidate_matches_hints{{candidates: {candidates}, removed: {removed}}}")
            }
            AmbigError::TooManyCandidates { count, max } => write!(f, "too_many_candidates{{{count} > {max}}}"),
            AmbigError::CandidateOutOfRange { index, count } => {
                write!(f, "candidate_out_of_range{{index: {index}, count: {count}}}")
            }
            AmbigError::Numeric(e) => write!(f, "numeric: {e}"),
            AmbigError::Frame(e) => write!(f, "frame: {e}"),
            AmbigError::Internal { reason } => write!(f, "internal: {reason}"),
        }
    }
}

impl std::error::Error for AmbigError {}

impl From<NumError> for AmbigError {
    fn from(e: NumError) -> Self {
        AmbigError::Numeric(e)
    }
}

impl From<XformError> for AmbigError {
    fn from(e: XformError) -> Self {
        AmbigError::Frame(e)
    }
}

/// The kind of a declared symmetry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymmetryKind {
    /// No symmetry declared: no merging.
    None,
    /// Rotational of the given order.
    Rotational(u32),
    /// Mirror plane.
    Mirror,
}

impl SymmetryKind {
    /// Stable code.
    pub const fn code(self) -> &'static str {
        match self {
            SymmetryKind::None => "none",
            SymmetryKind::Rotational(_) => "rotational",
            SymmetryKind::Mirror => "mirror",
        }
    }

    /// Order of the symmetry group: `n`, 2 for a mirror, 1 for none.
    pub const fn group_order(self) -> u32 {
        match self {
            SymmetryKind::None => 1,
            SymmetryKind::Rotational(n) => n,
            SymmetryKind::Mirror => 2,
        }
    }
}

/// Validated, normalised hints. Only [`validate_hints`] builds one.
#[derive(Debug, Clone, PartialEq)]
pub struct ValidHints {
    up: Option<([f64; 3], f64)>,
    axes: Option<AxisSet>,
    kind: SymmetryKind,
    axis: [f64; 3],
    point: [f64; 3],
    ops: Vec<Matrix3>,
    roi: Option<Vec<u64>>,
}

impl ValidHints {
    /// The up direction prescaled so its largest entry lies in `[1, 2)` (exact scaling), and
    /// the tolerance (`-0.0` read as `+0.0`).
    pub fn up(&self) -> Option<([f64; 3], f64)> {
        self.up
    }

    /// The allowed rotation axes.
    pub fn allowed_rotation_axes(&self) -> Option<AxisSet> {
        self.axes
    }

    /// The declared symmetry kind.
    pub fn symmetry(&self) -> SymmetryKind {
        self.kind
    }

    /// The symmetry axis (rotational) or plane normal (mirror), prescaled like the up
    /// direction; zero without a symmetry.
    pub fn symmetry_axis(&self) -> [f64; 3] {
        self.axis
    }

    /// The point on the symmetry axis or plane; zero without a symmetry.
    pub fn symmetry_point(&self) -> [f64; 3] {
        self.point
    }

    /// The symmetry operations the merge compares (`S_0` first): `n` rotations, the identity
    /// alone for a mirror, none without a symmetry.
    pub fn symmetry_operations(&self) -> &[Matrix3] {
        &self.ops
    }

    /// The region of interest, sorted ascending, without repeats.
    pub fn roi(&self) -> Option<&[u64]> {
        self.roi.as_deref()
    }
}

// ------------------------------------------------------------------------ exact scaling

fn biased_exp(x: f64) -> i32 {
    // The 11 exponent bits always fit an i32.
    ((x.to_bits() >> 52) & 0x7ff) as i32
}

/// `2^k` for `k` in `[-1022, 1023]`. Only [`scale2`] calls it, with `k` in that range for
/// every `k` in `[-2044, 2046]`; the callers of `scale2` stay within `[-1076, 1074]`.
fn pow2(k: i32) -> f64 {
    f64::from_bits(u64::from((k + 1023).unsigned_abs()) << 52)
}

fn imax(a: i32, b: i32) -> i32 {
    if b > a {
        b
    } else {
        a
    }
}

/// `x * 2^k`, as two multiplications when `2^k` is not a normal double (module docs).
fn scale2(x: f64, k: i32) -> f64 {
    if k > 1023 {
        (x * pow2(1023)) * pow2(k - 1023)
    } else if k < -1022 {
        (x * pow2(-1022)) * pow2(k + 1022)
    } else {
        x * pow2(k)
    }
}

fn max_exp(v: &[f64; 3]) -> i32 {
    v.iter().map(|x| biased_exp(*x)).fold(0, imax)
}

fn is_zero(v: &[f64; 3]) -> bool {
    v.iter().all(|x| *x == 0.0)
}

/// Prescaling of a non-zero vector (module docs): the scaled vector and the exponent `k`
/// with `scaled = v * 2^k`.
fn prescale(v: &[f64; 3]) -> ([f64; 3], i32) {
    let mut w = *v;
    let mut k = 0;
    if max_exp(&w) == 0 {
        w = w.map(|x| scale2(x, 54));
        k = 54;
    }
    let shift = 1023 - max_exp(&w);
    (w.map(|x| scale2(x, shift)), k + shift)
}

fn norm3(e: &[f64; 3]) -> Result<f64, AmbigError> {
    if is_zero(e) {
        return Ok(0.0);
    }
    let (s, k) = prescale(e);
    let r = fid_num::f::sqrt((s[0] * s[0] + s[1] * s[1]) + s[2] * s[2])?;
    Ok(scale2(r, -k))
}

fn max_abs(v: &[f64; 3]) -> Result<f64, AmbigError> {
    let mut m = 0.0;
    for x in v {
        m = fid_num::f::total_max(m, x.abs())?;
    }
    Ok(m)
}

fn sub3(a: &[f64; 3], b: &[f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add3(a: &[f64; 3], b: &[f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

// ------------------------------------------------------------------------------- hints

fn finite3(v: &[f64; 3]) -> bool {
    v.iter().all(|x| x.is_finite())
}

const fn bad_hint(field: &'static str, reason: InputReason) -> AmbigError {
    AmbigError::InvalidHints { field, reason }
}

fn direction(v: &[f64; 3], field: &'static str) -> Result<[f64; 3], AmbigError> {
    if !finite3(v) {
        return Err(bad_hint(field, InputReason::NotFinite));
    }
    if is_zero(v) {
        return Err(bad_hint(field, InputReason::ZeroLength));
    }
    Ok(prescale(v).0)
}

fn angle_in_range(x: f64) -> bool {
    (0.0..=core::f64::consts::PI).contains(&x)
}

/// Validates and normalises `hints` (module rule 1).
pub fn validate_hints(hints: &PrealignHints) -> Result<ValidHints, AmbigError> {
    let up = match &hints.up {
        None => None,
        Some(h) => {
            let d = direction(&h.direction, "up.direction")?;
            if !h.tolerance.is_finite() {
                return Err(bad_hint("up.tolerance", InputReason::NotFinite));
            }
            if !angle_in_range(h.tolerance) {
                return Err(bad_hint("up.tolerance", InputReason::OutOfRange));
            }
            Some((d, h.tolerance + 0.0))
        }
    };
    let (kind, axis, point, ops) = match &hints.symmetry {
        None => (SymmetryKind::None, [0.0; 3], [0.0; 3], Vec::new()),
        Some(Symmetry::Rotational { order, axis, point }) => {
            if *order < 2 {
                return Err(bad_hint("symmetry.order", InputReason::OrderBelowTwo));
            }
            if *order > MAX_SYMMETRY_ORDER {
                return Err(bad_hint("symmetry.order", InputReason::OrderTooLarge));
            }
            let a = direction(axis, "symmetry.axis")?;
            if !finite3(point) {
                return Err(bad_hint("symmetry.point", InputReason::NotFinite));
            }
            let mut ops = Vec::with_capacity(*order as usize);
            ops.push(IDENTITY);
            let n = f64::from(*order);
            for k in 1..*order {
                let angle = (core::f64::consts::TAU * f64::from(k)) / n;
                ops.push(AxisAngle { axis: a, angle }.to_matrix()?);
            }
            (SymmetryKind::Rotational(*order), a, *point, ops)
        }
        Some(Symmetry::Mirror { normal, point }) => {
            let n = direction(normal, "symmetry.normal")?;
            if !finite3(point) {
                return Err(bad_hint("symmetry.point", InputReason::NotFinite));
            }
            (SymmetryKind::Mirror, n, *point, vec![IDENTITY])
        }
    };
    let roi = match &hints.roi {
        None => None,
        Some(list) => {
            if list.is_empty() {
                return Err(bad_hint("roi", InputReason::Empty));
            }
            let mut sorted = list.clone();
            sorted.sort_unstable();
            if sorted.windows(2).any(|w| w[0] == w[1]) {
                return Err(bad_hint("roi", InputReason::DuplicateIndex));
            }
            Some(sorted)
        }
    };
    Ok(ValidHints { up, axes: hints.allowed_rotation_axes, kind, axis, point, ops, roi })
}

// ----------------------------------------------------------------------------- outcome

/// Why a candidate was removed by the hints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemovalReason {
    /// `up_direction`: the up deviation exceeds its tolerance.
    UpDirection,
    /// `rotation_axis`: the rotation about non-allowed axes exceeds `axis_tol`.
    RotationAxis,
}

impl RemovalReason {
    /// Stable code.
    pub const fn code(self) -> &'static str {
        match self {
            RemovalReason::UpDirection => "up_direction",
            RemovalReason::RotationAxis => "rotation_axis",
        }
    }
}

/// A candidate removed by the hints (REQ-001).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Removal {
    /// Input index.
    pub index: usize,
    /// The failed check.
    pub reason: RemovalReason,
    /// The computed angle, radians.
    pub value: f64,
    /// The effective tolerance it exceeded, radians.
    pub tolerance: f64,
}

/// A candidate merged into a better-ranked one by a symmetry operation (REQ-002).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Merge {
    /// Input index of the merged candidate.
    pub index: usize,
    /// Input index of the kept candidate it merged into.
    pub into: usize,
    /// The symmetry operation `k` (`S_k`; 0 is the identity).
    pub operation: u32,
    /// Translation of the pose distance, metres.
    pub translation: f64,
    /// Rotation of the pose distance, radians.
    pub rotation: f64,
}

/// How a tie of equal scores was broken (REQ-003).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TieBreak {
    /// `pose_bytes`: by the canonical pose bytes.
    PoseBytes,
    /// `input_index`: the poses are byte-identical too; by input index.
    InputIndex,
}

impl TieBreak {
    /// Stable code.
    pub const fn code(self) -> &'static str {
        match self {
            TieBreak::PoseBytes => "pose_bytes",
            TieBreak::InputIndex => "input_index",
        }
    }
}

/// Two adjacent survivors with equal scores, `first` ranked before `second` (input indices).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tie {
    /// Input index of the earlier one.
    pub first: usize,
    /// Input index of the later one.
    pub second: usize,
    /// The tie-break used.
    pub by: TieBreak,
}

/// The outcome kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmbigKind {
    /// `unique`: no other candidate scores alike at a distinct pose.
    Unique,
    /// `ambiguous`: several distinct poses score alike (REQ-004, REQ-ALN.PRE-003).
    Ambiguous,
    /// `chosen_by_user`: the caller's `candidate_index` (REQ-005).
    ChosenByUser,
}

impl AmbigKind {
    /// Stable code.
    pub const fn code(self) -> &'static str {
        match self {
            AmbigKind::Unique => "unique",
            AmbigKind::Ambiguous => "ambiguous",
            AmbigKind::ChosenByUser => "chosen_by_user",
        }
    }
}

/// A ranked candidate: its input index and the candidate (score with `-0.0` as `+0.0`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ranked {
    /// Input index.
    pub index: usize,
    /// The candidate.
    pub candidate: Candidate,
}

/// How many checks [`filter_candidates`] made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Checks {
    /// Hint checks (one per candidate and check evaluated).
    pub hint: u64,
    /// Pose comparisons (merge and ambiguity).
    pub pose: u64,
    /// Score-tolerance comparisons.
    pub score: u64,
}

/// The tolerances a call was judged against, after the rounding floors (module rule 4 and
/// section "Pose comparison").
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tolerances {
    /// Reference bounding-box centre, metres.
    pub reference_centre: [f64; 3],
    /// Effective relative score tolerance, `total_max(score_rel_tol, SCORE_REL_FLOOR)`.
    pub score_rel_tol: f64,
    /// Absolute score floor ([`SCORE_ABS_FLOOR`]).
    pub score_abs_floor: f64,
    /// Translation tolerance as given, metres; per pair the effective value is
    /// `total_max(total_max(tol, translation_floor_rel * scale), translation_floor_abs)`.
    pub pose_translation_tol: f64,
    /// Relative translation floor ([`TRANSLATION_FLOOR_REL`]).
    pub translation_floor_rel: f64,
    /// Absolute translation floor ([`TRANSLATION_FLOOR_ABS`]), in the scaled unit.
    pub translation_floor_abs: f64,
    /// The exponent `sigma` of the exact translation scaling (`2^-sigma`, 0 for none).
    pub translation_scale_exponent: i32,
    /// Effective rotation tolerance, `total_max(pose_rotation_tol, ANGLE_FLOOR)`.
    pub pose_rotation_tol: f64,
    /// Effective allowed-axes tolerance, `total_max(axis_tol, ANGLE_FLOOR)`.
    pub axis_tol: f64,
    /// Effective up tolerance, `total_max(up.tolerance, ANGLE_FLOOR)`, when an up hint is given.
    pub up_tol: Option<f64>,
}

/// The result of [`filter_candidates`]. Only that function builds one.
#[derive(Debug, Clone, PartialEq)]
pub struct AmbigOutcome {
    kind: AmbigKind,
    ranked: Vec<Ranked>,
    selected: Vec<usize>,
    contenders: Vec<usize>,
    removed: Vec<Removal>,
    merged: Vec<Merge>,
    ties: Vec<Tie>,
    symmetry: SymmetryKind,
    operations: u32,
    checks: Checks,
    hints: ValidHints,
    tolerances: Tolerances,
}

impl AmbigOutcome {
    /// `unique`, `ambiguous` or `chosen_by_user`.
    pub fn kind(&self) -> AmbigKind {
        self.kind
    }

    /// Every candidate after hints and merging, in rank order.
    pub fn ranked(&self) -> &[Ranked] {
        &self.ranked
    }

    /// The ranks the outcome returns: `[0]` (unique), rank 0 and every contender
    /// (ambiguous), or the chosen rank.
    pub fn selected(&self) -> &[usize] {
        &self.selected
    }

    /// The candidates the outcome returns, in the order of [`Self::selected`].
    pub fn candidates(&self) -> Vec<Ranked> {
        self.selected.iter().filter_map(|r| self.ranked.get(*r).copied()).collect()
    }

    /// Ranks (at least 1) that score within the tolerance of the best at a distinct pose.
    pub fn contenders(&self) -> &[usize] {
        &self.contenders
    }

    /// Candidates removed by the hints, in input order.
    pub fn removed(&self) -> &[Removal] {
        &self.removed
    }

    /// Candidates merged by the symmetry, in rank order.
    pub fn merged(&self) -> &[Merge] {
        &self.merged
    }

    /// Ties of equal scores and how each was broken, in rank order.
    pub fn ties(&self) -> &[Tie] {
        &self.ties
    }

    /// Number of candidates removed by the hints.
    pub fn removed_by_hints(&self) -> usize {
        self.removed.len()
    }

    /// Number of candidates merged by the symmetry.
    pub fn merged_by_symmetry(&self) -> usize {
        self.merged.len()
    }

    /// The declared symmetry.
    pub fn symmetry(&self) -> SymmetryKind {
        self.symmetry
    }

    /// Number of symmetry operations compared per pair (0 without a symmetry).
    pub fn operations(&self) -> u32 {
        self.operations
    }

    /// The validated hints the call applied.
    pub fn hints(&self) -> &ValidHints {
        &self.hints
    }

    /// The effective tolerances the call was judged against.
    pub fn tolerances(&self) -> Tolerances {
        self.tolerances
    }

    /// How many checks were made.
    pub fn checks(&self) -> Checks {
        self.checks
    }

    /// The outcome as canonical JSON (RFC 8785, kernel convention: every scalar a string,
    /// floats as 16 lowercase hex digits of their bits, `-0.0` written as `+0.0`). Schema
    /// `fid.prealign-ambig/1`; every member is always written: `outcome`, `ranked` (every
    /// candidate after hints and merging, in rank order), `returned` (the ranks the outcome
    /// returns; for `ambiguous` the best and every contender, not a resolved choice),
    /// `contenders`, `removed`, `removed_by_hints`, `merged`, `merged_by_symmetry`, `ties`,
    /// `checks`, `hints` (each of `up`, `allowed_axes`, `symmetry`, `roi` with `kind`
    /// `none` when the hint was absent; directions as prescaled and used, the up tolerance
    /// effective) and `tolerances` (see [`Tolerances`]).
    pub fn canonical_json(&self) -> Result<Vec<u8>, AmbigError> {
        let s = |x: &str| Json::Str(x.to_owned());
        let n = |x: usize| Json::Str(x.to_string());
        let h = |x: f64| Json::Str(hex(x));
        let obj = |m: Vec<(&str, Json)>| Json::Obj(m.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
        let ranked = self
            .ranked
            .iter()
            .map(|r| {
                let rm = r.candidate.pose.r();
                let pose = obj(vec![
                    ("r", Json::Arr(rm.iter().flatten().map(|x| h(*x)).collect())),
                    ("t", Json::Arr(r.candidate.pose.t().iter().map(|x| h(*x)).collect())),
                ]);
                obj(vec![
                    ("index", n(r.index)),
                    ("inlier_fraction", h(r.candidate.inlier_fraction)),
                    ("pose", pose),
                    ("score", h(r.candidate.score)),
                ])
            })
            .collect();
        let removed = self
            .removed
            .iter()
            .map(|r| {
                obj(vec![
                    ("index", n(r.index)),
                    ("reason", s(r.reason.code())),
                    ("tolerance", h(r.tolerance)),
                    ("value", h(r.value)),
                ])
            })
            .collect();
        let merged = self
            .merged
            .iter()
            .map(|m| {
                obj(vec![
                    ("index", n(m.index)),
                    ("into", n(m.into)),
                    ("operation", Json::Str(m.operation.to_string())),
                    ("rotation", h(m.rotation)),
                    ("translation", h(m.translation)),
                ])
            })
            .collect();
        let ties = self
            .ties
            .iter()
            .map(|t| obj(vec![("by", s(t.by.code())), ("first", n(t.first)), ("second", n(t.second))]))
            .collect();
        let doc = obj(vec![
            (
                "checks",
                obj(vec![
                    ("hint", Json::Str(self.checks.hint.to_string())),
                    ("pose", Json::Str(self.checks.pose.to_string())),
                    ("score", Json::Str(self.checks.score.to_string())),
                ]),
            ),
            ("contenders", Json::Arr(self.contenders.iter().map(|r| n(*r)).collect())),
            ("hints", self.hints_json()),
            ("merged", Json::Arr(merged)),
            ("merged_by_symmetry", n(self.merged.len())),
            ("outcome", s(self.kind.code())),
            ("ranked", Json::Arr(ranked)),
            ("removed", Json::Arr(removed)),
            ("removed_by_hints", n(self.removed.len())),
            ("returned", Json::Arr(self.selected.iter().map(|r| n(*r)).collect())),
            ("schema", s(AMBIG_SCHEMA)),
            ("tolerances", self.tolerances_json()),
            ("ties", Json::Arr(ties)),
        ]);
        to_canonical(&doc).map_err(|_| AmbigError::Internal { reason: "outcome JSON has a repeated key" })
    }

    /// The `hints` member: every hint kind is present, `none` when the hint was absent.
    fn hints_json(&self) -> Json {
        let v = &self.hints;
        let none = || jobj(vec![("kind", jstr("none"))]);
        let up = match (v.up, self.tolerances.up_tol) {
            (Some((d, _)), Some(tol)) => {
                jobj(vec![("direction", jvec(&d)), ("kind", jstr("up")), ("tolerance", Json::Str(hex(tol)))])
            }
            _ => none(),
        };
        let axes = match v.axes {
            None => none(),
            Some(a) => {
                let allowed: String =
                    [(a.x, 'x'), (a.y, 'y'), (a.z, 'z')].iter().filter(|(on, _)| *on).map(|(_, c)| *c).collect();
                jobj(vec![("allowed", Json::Str(allowed)), ("kind", jstr("axes"))])
            }
        };
        let mut sym = vec![
            ("kind", jstr(v.kind.code())),
            ("operations", Json::Str(self.operations.to_string())),
            ("order", Json::Str(v.kind.group_order().to_string())),
        ];
        match v.kind {
            SymmetryKind::None => {}
            SymmetryKind::Rotational(_) => {
                sym.push(("axis", jvec(&v.axis)));
                sym.push(("point", jvec(&v.point)));
            }
            SymmetryKind::Mirror => {
                sym.push(("normal", jvec(&v.axis)));
                sym.push(("point", jvec(&v.point)));
            }
        }
        let roi = match &v.roi {
            None => none(),
            Some(r) => jobj(vec![("count", Json::Str(r.len().to_string())), ("kind", jstr("roi"))]),
        };
        jobj(vec![("allowed_axes", axes), ("roi", roi), ("symmetry", jobj(sym)), ("up", up)])
    }

    /// The `tolerances` member (see [`Tolerances`]).
    fn tolerances_json(&self) -> Json {
        let t = &self.tolerances;
        let h = |x: f64| Json::Str(hex(x));
        jobj(vec![
            ("axis_tol", h(t.axis_tol)),
            ("pose_rotation_tol", h(t.pose_rotation_tol)),
            ("pose_translation_tol", h(t.pose_translation_tol)),
            ("reference_centre", jvec(&t.reference_centre)),
            ("score_abs_floor", h(t.score_abs_floor)),
            ("score_rel_tol", h(t.score_rel_tol)),
            ("translation_floor_abs", h(t.translation_floor_abs)),
            ("translation_floor_rel", h(t.translation_floor_rel)),
            ("translation_scale_exponent", Json::Str(t.translation_scale_exponent.to_string())),
        ])
    }
}

fn jstr(x: &str) -> Json {
    Json::Str(x.to_owned())
}

fn jobj(m: Vec<(&str, Json)>) -> Json {
    Json::Obj(m.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn jvec(v: &[f64; 3]) -> Json {
    Json::Arr(v.iter().map(|x| Json::Str(hex(*x))).collect())
}

/// 16 lowercase hex digits of the bits of `x` with `-0.0` as `+0.0`.
fn hex(x: f64) -> String {
    format!("{:016x}", (x + 0.0).to_bits())
}

/// The canonical pose bytes (module rule 6).
pub(crate) fn pose_bytes(p: &Rigid) -> [u8; 96] {
    let mut out = [0u8; 96];
    let r = p.r();
    let t = p.t();
    let vals = r.iter().flatten().chain(t.iter());
    for (chunk, x) in out.chunks_exact_mut(8).zip(vals) {
        chunk.copy_from_slice(&(*x + 0.0).to_bits().to_be_bytes());
    }
    out
}

// ------------------------------------------------------------------------- the function

const fn bad_option(field: &'static str, reason: InputReason) -> AmbigError {
    AmbigError::InvalidOptions { field, reason }
}

fn check_option(field: &'static str, x: f64, ok: bool) -> Result<(), AmbigError> {
    if !x.is_finite() {
        return Err(bad_option(field, InputReason::NotFinite));
    }
    if !ok {
        return Err(bad_option(field, InputReason::OutOfRange));
    }
    Ok(())
}

fn validate_options(o: &AmbigOptions) -> Result<(), AmbigError> {
    if !finite3(&o.reference_centre) {
        return Err(bad_option("reference_centre", InputReason::NotFinite));
    }
    check_option("score_rel_tol", o.score_rel_tol, (0.0..=1.0).contains(&o.score_rel_tol))?;
    check_option("pose_translation_tol", o.pose_translation_tol, o.pose_translation_tol >= 0.0)?;
    check_option("pose_rotation_tol", o.pose_rotation_tol, angle_in_range(o.pose_rotation_tol))?;
    check_option("axis_tol", o.axis_tol, angle_in_range(o.axis_tol))
}

fn validate_candidates(cands: &[Candidate]) -> Result<(), AmbigError> {
    for (index, c) in cands.iter().enumerate() {
        if !c.score.is_finite() {
            return Err(AmbigError::NanInput { index, field: "score" });
        }
        if !c.inlier_fraction.is_finite() {
            return Err(AmbigError::NanInput { index, field: "inlier_fraction" });
        }
    }
    for (index, c) in cands.iter().enumerate() {
        if !(0.0..=1.0).contains(&c.inlier_fraction) {
            return Err(AmbigError::InvalidCandidate { index, field: "inlier_fraction" });
        }
    }
    Ok(())
}

/// The up deviation of rotation `r` for the prescaled direction `d` (module rule 4).
fn up_deviation(r: &Matrix3, d: &[f64; 3]) -> Result<f64, AmbigError> {
    let rd = mat_vec(r, d);
    let c0 = d[1] * rd[2] - d[2] * rd[1];
    let c1 = d[2] * rd[0] - d[0] * rd[2];
    let c2 = d[0] * rd[1] - d[1] * rd[0];
    let s = fid_num::f::sqrt((c0 * c0 + c1 * c1) + c2 * c2)?;
    let co = (d[0] * rd[0] + d[1] * rd[1]) + d[2] * rd[2];
    Ok(fid_num::f::atan2(s, co)?)
}

/// The swing of `r` away from rotations about the allowed axes (module rule 4).
fn off_axis_rotation(r: &Matrix3, axes: &AxisSet) -> Result<f64, AmbigError> {
    let q = Quaternion::from_matrix(r)?;
    let mut aw2 = q.w * q.w;
    let mut na2 = 0.0;
    for (allowed, c) in [(axes.x, q.x), (axes.y, q.y), (axes.z, q.z)] {
        if allowed {
            aw2 += c * c;
        } else {
            na2 += c * c;
        }
    }
    Ok(2.0 * fid_num::f::atan2(fid_num::f::sqrt(na2)?, fid_num::f::sqrt(aw2)?)?)
}

/// A survivor prepared for pose comparisons, translations in the scaled unit.
struct Prepared {
    r: Matrix3,
    t: [f64; 3],
    t_mag: f64,
    /// Centre image `m` under the identity.
    m0: [f64; 3],
}

/// Pose comparison context (module section "Pose comparison").
struct Geometry {
    sigma: i32,
    c: [f64; 3],
    p: [f64; 3],
    base_mag: f64,
    t_tol: f64,
    r_tol: f64,
}

impl Geometry {
    /// `(W, m)` of candidate `x` under operation `s` (`k = 0` when `s` is `None`).
    fn image(&self, x: &Prepared, s: Option<&Matrix3>) -> ([f64; 3], Matrix3) {
        match s {
            None => (x.m0, x.r),
            Some(s) => {
                let u = add3(&mat_t_vec(s, &sub3(&self.c, &self.p)), &self.p);
                (mat_t_vec(&x.r, &sub3(&u, &x.t)), mat_mul(s, &x.r))
            }
        }
    }

    /// Translation (scaled unit) and rotation between image `(m, w)` of one candidate and
    /// candidate `y` under the identity, and whether they are within the tolerances.
    fn compare(&self, m: &[f64; 3], w: &Matrix3, x_mag: f64, y: &Prepared) -> Result<(f64, f64, bool), AmbigError> {
        let dist = norm3(&sub3(m, &y.m0))?;
        let mm = mat_mul(&y.r, &transpose(w));
        let a = [mm[2][1] - mm[1][2], mm[0][2] - mm[2][0], mm[1][0] - mm[0][1]];
        let sn = 0.5 * fid_num::f::sqrt((a[0] * a[0] + a[1] * a[1]) + a[2] * a[2])?;
        let cs = 0.5 * (((mm[0][0] + mm[1][1]) + mm[2][2]) - 1.0);
        let angle = fid_num::f::atan2(sn, cs)?;
        let scale = (self.base_mag + x_mag) + y.t_mag;
        let t_eff = fid_num::f::total_max(
            fid_num::f::total_max(self.t_tol, TRANSLATION_FLOOR_REL * scale)?,
            TRANSLATION_FLOOR_ABS,
        )?;
        Ok((dist, angle, dist <= t_eff && angle <= self.r_tol))
    }
}

fn score_within(best: f64, s: f64, rel: f64) -> Result<bool, AmbigError> {
    let gap = best - s;
    let b = best.abs();
    let tol = fid_num::f::total_max(fid_num::f::total_max(rel * b, SCORE_REL_FLOOR * b)?, SCORE_ABS_FLOOR)?;
    Ok(gap <= tol)
}

/// Applies the hints, merges symmetric candidates, ranks and decides (module rules 1 to 9).
pub fn filter_candidates(
    cands: &[Candidate],
    hints: &PrealignHints,
    opts: AmbigOptions,
) -> Result<AmbigOutcome, AmbigError> {
    let hints = validate_hints(hints)?;
    validate_candidates(cands)?;
    validate_options(&opts)?;
    let mut checks = Checks::default();

    // Rule 4: hint filter.
    let angle_tol = |t: f64| fid_num::f::total_max(t, ANGLE_FLOOR);
    let up_tol = match hints.up {
        Some((_, t)) => angle_tol(t)?,
        None => 0.0,
    };
    let axis_tol = angle_tol(opts.axis_tol)?;
    let mut removed = Vec::new();
    let mut survivors: Vec<(usize, Candidate)> = Vec::new();
    for (index, c) in cands.iter().enumerate() {
        let r = c.pose.r();
        let mut reason = None;
        if let Some((d, _)) = &hints.up {
            checks.hint += 1;
            let dev = up_deviation(&r, d)?;
            if dev > up_tol {
                reason = Some((RemovalReason::UpDirection, dev, up_tol));
            }
        }
        if let (None, Some(axes)) = (reason, &hints.axes) {
            checks.hint += 1;
            let off = off_axis_rotation(&r, axes)?;
            if off > axis_tol {
                reason = Some((RemovalReason::RotationAxis, off, axis_tol));
            }
        }
        match reason {
            Some((reason, value, tolerance)) => removed.push(Removal { index, reason, value, tolerance }),
            None => survivors.push((
                index,
                Candidate { pose: c.pose, score: c.score + 0.0, inlier_fraction: c.inlier_fraction + 0.0 },
            )),
        }
    }
    // Rule 5.
    if survivors.is_empty() {
        return Err(AmbigError::NoCandidateMatchesHints { candidates: cands.len(), removed: removed.len() });
    }

    // Rule 6: rank, ties reported.
    let mut keyed: Vec<(usize, Candidate, [u8; 96])> =
        survivors.into_iter().map(|(i, c)| (i, c, pose_bytes(&c.pose))).collect();
    let mut order_err = None;
    keyed.sort_by(|a, b| {
        let by_score = fid_num::f::total_cmp(b.1.score, a.1.score).unwrap_or_else(|e| {
            order_err = Some(e);
            Ordering::Equal
        });
        by_score.then_with(|| a.2.cmp(&b.2)).then_with(|| a.0.cmp(&b.0))
    });
    if let Some(e) = order_err {
        return Err(AmbigError::Numeric(e));
    }
    let mut ties = Vec::new();
    for w in keyed.windows(2) {
        if let [a, b] = w {
            if a.1.score.to_bits() == b.1.score.to_bits() {
                let by = if a.2 == b.2 { TieBreak::InputIndex } else { TieBreak::PoseBytes };
                ties.push(Tie { first: a.0, second: b.0, by });
            }
        }
    }

    // Pose-comparison setup (exact translation scaling).
    let symmetric = hints.kind != SymmetryKind::None;
    let mut e_max = max_exp(&opts.reference_centre);
    if symmetric {
        e_max = imax(e_max, max_exp(&hints.point));
    }
    for (_, c, _) in &keyed {
        e_max = imax(e_max, max_exp(&c.pose.t()));
    }
    let sigma = if e_max > SCALE_EXP_LIMIT { e_max - SCALE_EXP_LIMIT } else { 0 };
    let sc = |v: [f64; 3]| v.map(|x| scale2(x, -sigma));
    let c_s = sc(opts.reference_centre);
    let p_s = if symmetric { sc(hints.point) } else { [0.0; 3] };
    let base_mag = max_abs(&c_s)? + 2.0 * max_abs(&p_s)?;
    let geo = Geometry {
        sigma,
        c: c_s,
        p: p_s,
        base_mag,
        t_tol: scale2(opts.pose_translation_tol, -sigma),
        r_tol: angle_tol(opts.pose_rotation_tol)?,
    };
    let mut prepared = Vec::with_capacity(keyed.len());
    for (_, c, _) in &keyed {
        let r = c.pose.r();
        let t = sc(c.pose.t());
        let m0 = mat_t_vec(&r, &sub3(&geo.c, &t));
        prepared.push(Prepared { r, t, t_mag: max_abs(&t)?, m0 });
    }

    // Rule 7: symmetry merge.
    let mut kept: Vec<usize> = Vec::new();
    let mut merged = Vec::new();
    if symmetric {
        if keyed.len() > MAX_SYMMETRY_CANDIDATES {
            return Err(AmbigError::TooManyCandidates { count: keyed.len(), max: MAX_SYMMETRY_CANDIDATES });
        }
        for (pos, (x, key)) in prepared.iter().zip(&keyed).enumerate() {
            let images: Vec<([f64; 3], Matrix3)> =
                hints.ops.iter().enumerate().map(|(k, s)| geo.image(x, if k == 0 { None } else { Some(s) })).collect();
            let mut found = None;
            'kept: for &kj in &kept {
                let (Some(y), Some(into)) = (prepared.get(kj), keyed.get(kj)) else {
                    return Err(AmbigError::Internal { reason: "kept rank out of range" });
                };
                for (k, (m, w)) in images.iter().enumerate() {
                    checks.pose += 1;
                    let (dist, angle, within) = geo.compare(m, w, x.t_mag, y)?;
                    if within {
                        found = Some((into.0, k, dist, angle));
                        break 'kept;
                    }
                }
            }
            match found {
                Some((into, k, dist, angle)) => merged.push(Merge {
                    index: key.0,
                    into,
                    operation: u32::try_from(k)
                        .map_err(|_| AmbigError::Internal { reason: "operation index above u32" })?,
                    translation: scale2(dist, geo.sigma),
                    rotation: angle,
                }),
                None => kept.push(pos),
            }
        }
    } else {
        kept = (0..keyed.len()).collect();
    }
    let ranked: Vec<Ranked> = kept
        .iter()
        .filter_map(|p| keyed.get(*p))
        .map(|(index, candidate, _)| Ranked { index: *index, candidate: *candidate })
        .collect();
    let prep_ranked: Vec<&Prepared> = kept.iter().filter_map(|p| prepared.get(*p)).collect();
    if ranked.len() != kept.len() || prep_ranked.len() != kept.len() {
        return Err(AmbigError::Internal { reason: "ranked list lost an entry" });
    }

    // Rule 8.
    if let Some(index) = opts.candidate_index {
        if index >= ranked.len() {
            return Err(AmbigError::CandidateOutOfRange { index, count: ranked.len() });
        }
    }

    // Rule 9: ambiguity.
    let mut contenders = Vec::new();
    if let (Some(best), Some(best_prep)) = (ranked.first(), prep_ranked.first()) {
        for (rank, (r, x)) in ranked.iter().zip(&prep_ranked).enumerate().skip(1) {
            checks.score += 1;
            if !score_within(best.candidate.score, r.candidate.score, opts.score_rel_tol)? {
                continue;
            }
            checks.pose += 1;
            let (_, _, within) = geo.compare(&x.m0, &x.r, x.t_mag, best_prep)?;
            if !within {
                contenders.push(rank);
            }
        }
    }
    let operations =
        u32::try_from(hints.ops.len()).map_err(|_| AmbigError::Internal { reason: "operation count above u32" })?;
    let (kind, selected) = match opts.candidate_index {
        Some(index) => (AmbigKind::ChosenByUser, vec![index]),
        None if contenders.is_empty() => (AmbigKind::Unique, vec![0]),
        None => (AmbigKind::Ambiguous, core::iter::once(0).chain(contenders.iter().copied()).collect()),
    };
    Ok(AmbigOutcome {
        kind,
        ranked,
        selected,
        contenders,
        removed,
        merged,
        ties,
        symmetry: hints.kind,
        operations,
        checks,
        tolerances: Tolerances {
            reference_centre: opts.reference_centre.map(|x| x + 0.0),
            score_rel_tol: fid_num::f::total_max(opts.score_rel_tol, SCORE_REL_FLOOR)?,
            score_abs_floor: SCORE_ABS_FLOOR,
            pose_translation_tol: opts.pose_translation_tol + 0.0,
            translation_floor_rel: TRANSLATION_FLOOR_REL,
            translation_floor_abs: TRANSLATION_FLOOR_ABS,
            translation_scale_exponent: geo.sigma,
            pose_rotation_tol: geo.r_tol,
            axis_tol,
            up_tol: hints.up.map(|_| up_tol),
        },
        hints,
    })
}
