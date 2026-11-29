//! Recognition of NURBS-encoded primitives. Spec node `GEO.CAD.NOMINAL.RECOG`.
//!
//! [`recognise_face`] and [`recognise_edge`] are the single entry point for nominal elements:
//! analytic geometry goes to `GEO.CAD.NOMINAL.DIRECT` unchanged ([`Recognition::Direct`],
//! REQ-003); NURBS geometry is recognised as a plane, sphere, cylinder, cone or torus (faces) or
//! a line or circle (edges) within a tolerance ([`Recognition::Element`], REQ-001), or reported
//! as [`Recognition::NotRecognised`] with the best candidate and every candidate's outcome
//! (REQ-002). Nothing is ever approximated silently: a recognised element carries the
//! measured maximum deviation, the sample counts and the tolerance it was judged against.
//!
//! # Parameters (REQ-006)
//!
//! [`RecogParams`]: `tol_m` must be finite and positive, `grid` in `3..=129`
//! ([`RecogError::BadParameter`], tolerance first). They are checked before anything else,
//! also for analytic geometry. A tolerance below the rounding resolution of the face or edge
//! ([`resolution_floor_m`]) cannot be applied and is refused with
//! [`RecogError::ToleranceBelowResolution`].
//!
//! # Samples (faces)
//!
//! - The grid: `n x n` parameters over the NURBS domain `[u0, u1] x [v0, v1]`, row-major
//!   (`i` along `u`, `j` along `v`), `u_i = u0 + (u1 - u0) (i / (n - 1))` and `u_{n-1} = u1`
//!   exactly (the same in `v`). On a face with loops only the parameters that
//!   `topo::trim::classify_uv` classifies `Inside` or `OnBoundary` at the band
//!   [`TRIM_BAND_M`] are kept; a face without loops keeps all `n^2`. No kept grid point is
//!   [`RecogError::NoSamples`].
//! - Plus [`SAMPLES_PER_EDGE`] = 33 points on every distinct boundary edge of the face (ascending
//!   edge order, each edge once even when two coedges use it), at
//!   `t_k = t0 + (t1 - t0) (k / 32)` over the edge's parameter range (`t_32 = t1`). An edge
//!   without a curve is [`RecogError::EdgeWithoutCurve`]; more than [`MAX_BOUNDARY_EDGES`]
//!   distinct edges is [`RecogError::TooManyBoundaryEdges`].
//!
//! # Candidates (faces)
//!
//! Built from the differential geometry at the **centre sample**: the kept grid point with a
//! defined normal nearest the domain centre in grid steps (`(2i - n + 1)^2 + (2j - n + 1)^2`,
//! exact integers; ties to the lower row-major index). With `p` its point, `n = Su x Sv / |..|`,
//! the principal curvatures `k1 >= k2` (signed against `n`) and directions `d1`, `d2` of
//! `GEO.NURBS.EVAL`, and `kv` the curvature of variant `v` (`k1` for variant 0, `k2` for
//! variant 1, the other direction `d_other`):
//!
//! - **plane**: through `p`, axis `n`, reference direction `Su` made orthogonal to `n`.
//! - **sphere**: centre `p + n / H` (`H` the mean curvature), radius `1 / |H|`.
//! - **cylinder** (two variants): axis through `p + n / kv` along `d_other`, radius `1 / |kv|`.
//! - **cone** (two variants): the axis passes through `A = p + n / kv`; its direction `e` is
//!   the one every cone normal makes the same angle with, `(n_a - n) x (n_b - n)` for the kept
//!   grid point `a` whose normal differs most from `n` and the point `b` that maximises that
//!   cross product (ties to the lower index); `e` is turned so that `(A - p) . e > 0` (the
//!   radius grows along `e`). Half-angle `atan2(|n . e|, |n x e|)`; the placement origin is the
//!   foot of `p` on the axis, the radius there `|p - foot|`.
//! - **torus** (two variants): `kv` is taken as the tube curvature, minor radius `1 / |kv|`;
//!   every kept grid point with a normal gives a tube centre `C = q + n_q / kv`; the spine
//!   circle is the circumcircle of the centre sample's `C1`, the centre `C2` farthest from it
//!   and the centre `C3` that maximises `|(C2 - C1) x (C3 - C1)|` (ties to the lower index):
//!   its centre is the torus centre, its normal the axis, its radius the major radius.
//!
//! A candidate that cannot be built gets a typed [`NotBuilt`] reason (no principal directions,
//! a zero curvature, a spread of normals or tube centres below [`DEGENERATE_REL`], or the
//! GEO.NURBS.ANALYTIC constructor refusing the values). The material side of a built surface
//! comes from the sign of the curvature that placed it (`p - centre = -n / k`, so the natural
//! normal points to the outer side exactly when `k < 0`; a plane's axis is `n` itself), turned
//! by the face sense as in DIRECT.
//!
//! # Candidates (edges)
//!
//! From the sample `t_16` (or, if `C'` is zero there, the nearest sample with `C' != 0`,
//! lower `k` first): **line** through `C(t)` along `C' / |C'|`; **circle** with centre
//! `C + N / kappa` (`N` the principal normal, `kappa = |C''_perp| / |C'|^2`), axis
//! `T x N`, radius `1 / kappa`. A zero `C''_perp` gives [`NotBuilt::ZeroCurvature`].
//!
//! # Verification and choice (REQ-001, REQ-002, REQ-004)
//!
//! Every built candidate is verified on **every** sample (kept grid points, then edge points,
//! in that order) by GEO.NURBS.ANALYTIC closed-form inversion; its deviation is the maximum
//! distance in total order (the first sample reaching it is reported). A candidate whose own
//! resolution (`2^-48` of its origin, size and sample magnitudes, at least the geometry's
//! floor) exceeds `tol_m` is not verified ([`CandidateResult::BelowResolution`]): a huge
//! sphere or cylinder fitted to rounding noise on a plane could otherwise pass on rounding. All candidates are
//! built and verified, so every outcome is reported, also those after the choice. A kind's
//! best variant is the one with the smaller deviation (ties: variant 0). The element is the
//! first kind in the fixed order plane, sphere, cylinder, cone, torus (line, circle for
//! edges) whose best deviation is at most `tol_m`, with `method = Recognised` and that
//! deviation. Otherwise [`NotRecognised`] names the built candidate of smallest deviation
//! (ties: the earlier one in the order) or none.
//!
//! The decision compares computed (rounded) distances with `tol_m`; within
//! [`resolution_floor_m`] of `tol_m` it rests on the rounding and the result says so
//! (`near_tolerance`). A recognised element's extent is not computed:
//! [`Extent::NotDefined`]; the sources bound it.
//!
//! # Determinism (REQ-005, KNP-1)
//!
//! Binary64 `+ - * /` one operation at a time (no FMA, no `f64::min` or `f64::max`), square
//! roots, `hypot` and `atan2` from `fid_num`, total-order maxima, every loop bounded by the
//! grid, the boundary edge count and the fixed candidate list; vectors only, no hash
//! containers; the sample set is fixed by the face and the grid size. D0.

use core::fmt;

use fid_geo_nurbs::{
    surface_curvature, surface_normal, AnalyticError, AnalyticSurface, Circle, Cone, Curvature, Curve, CurveDerivs,
    Cylinder, EvalError, Line, NurbsCurve, NurbsSurface, Placement, Plane, Sphere, Surface, Torus,
};

use super::direct::{map_edge, map_face, DirectError};
use super::types::{DirectResult, Extent, Material, NominalElement, NominalKind, NominalParams};
use crate::topo::{
    classify_uv, derive_pcurves, Body, CurveDef, EdgeIx, EntityKind, FaceIx, Frame, PcurveError, Pcurves, Sense,
    TopologyId, TrimClass, TrimError, TrimIndex, DEFAULT_TOL_M,
};

/// Default recognition tolerance, metres (REQ-001; [unverified] pending STEP corpora).
pub const DEFAULT_RECOG_TOL_M: f64 = 1e-7;

/// Default grid size `n` (REQ-001 scope; [unverified] pending STEP corpora).
pub const DEFAULT_GRID: u32 = 17;

/// Smallest accepted grid size (REQ-006).
pub const GRID_MIN: u32 = 3;

/// Largest accepted grid size (REQ-006).
pub const GRID_MAX: u32 = 129;

/// Samples per boundary edge of a face, and per recognised edge.
pub const SAMPLES_PER_EDGE: usize = 33;

/// Most distinct boundary edges a face may have (bounds the sample count at
/// `129^2 + 33 * 4096`).
pub const MAX_BOUNDARY_EDGES: usize = 4096;

/// Boundary band of the trim classification of grid points, metres (the GEO.CAD.TOPO.PCURVE
/// default derivation tolerance).
pub const TRIM_BAND_M: f64 = DEFAULT_TOL_M;

/// Construction gate: a spread of normals or tube centres, or a cross product, at most this
/// fraction of its natural scale is too degenerate to place a cone axis or a spine circle
/// ([`NotBuilt::Degenerate`]). It gates construction only, never acceptance [unverified].
pub const DEGENERATE_REL: f64 = 1.0 / 1_073_741_824.0;

/// Relative factor of [`resolution_floor_m`]: `2^-40`, the conservative NURBS evaluation guard
/// of GEO.CAD.TOPO.TRIM [unverified].
pub const RESOLUTION_REL: f64 = 1.0 / 1_099_511_627_776.0;

/// Relative factor of a candidate's own resolution: `2^-48` of the magnitudes in its
/// closed-form inversion (the analytic evaluation guard of GEO.CAD.TOPO.TRIM [unverified]).
pub const CANDIDATE_REL: f64 = 1.0 / 281_474_976_710_656.0;

/// Absolute floor of [`resolution_floor_m`], metres: above `f64::MIN_POSITIVE * 2^58`, so the
/// squares and products of distances at the floor stay normal binary64 numbers.
pub const RESOLUTION_ABS_M: f64 = 1e-290;

/// Recognition parameters (REQ-006: checked on every call).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RecogParams {
    /// Recognition tolerance, metres: finite and positive.
    pub tol_m: f64,
    /// Grid size `n` (an `n x n` parameter grid), in `GRID_MIN..=GRID_MAX`.
    pub grid: u32,
}

impl Default for RecogParams {
    fn default() -> Self {
        RecogParams { tol_m: DEFAULT_RECOG_TOL_M, grid: DEFAULT_GRID }
    }
}

/// Why recognition could not run.
#[derive(Debug, Clone, PartialEq)]
pub enum RecogError {
    /// `tol_m` not finite and positive, or `grid` outside `3..=129` (REQ-006). `name` is
    /// `tol_m` or `grid`.
    BadParameter { name: &'static str, value: f64 },
    /// The face or edge index is not in the body.
    UnknownEntity { kind: EntityKind, index: usize },
    /// Analytic geometry: DIRECT refused it (its error, unchanged).
    Direct(DirectError),
    /// `tol_m` is below the rounding resolution of the geometry: no decision at that
    /// tolerance is meaningful.
    ToleranceBelowResolution { tol_m: f64, floor_m: f64 },
    /// A boundary edge of the face has no curve to sample.
    EdgeWithoutCurve { edge: EdgeIx },
    /// The face has more distinct boundary edges than [`MAX_BOUNDARY_EDGES`].
    TooManyBoundaryEdges { edges: usize, max: usize },
    /// Pcurve derivation for the trim refused the body.
    Pcurve(PcurveError),
    /// The trim index or a grid point's classification failed (undecidable boundary, budget,
    /// mismatched pcurves).
    Trim(TrimError),
    /// No grid point of the face is inside its trim.
    NoSamples,
    /// The surface could not be evaluated at a grid point.
    SurfaceEval { u: f64, v: f64, error: EvalError },
    /// An edge curve could not be evaluated at a sample.
    CurveEval { edge: EdgeIx, t: f64, error: EvalError },
    /// A parameter range or grid coordinate overflowed.
    NonFinite,
}

impl RecogError {
    /// Stable variant name.
    pub fn code(&self) -> &'static str {
        match self {
            RecogError::BadParameter { .. } => "BadParameter",
            RecogError::UnknownEntity { .. } => "UnknownEntity",
            RecogError::Direct(_) => "Direct",
            RecogError::ToleranceBelowResolution { .. } => "ToleranceBelowResolution",
            RecogError::EdgeWithoutCurve { .. } => "EdgeWithoutCurve",
            RecogError::TooManyBoundaryEdges { .. } => "TooManyBoundaryEdges",
            RecogError::Pcurve(_) => "Pcurve",
            RecogError::Trim(_) => "Trim",
            RecogError::NoSamples => "NoSamples",
            RecogError::SurfaceEval { .. } => "SurfaceEval",
            RecogError::CurveEval { .. } => "CurveEval",
            RecogError::NonFinite => "NonFinite",
        }
    }
}

impl fmt::Display for RecogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RecogError::BadParameter { name, value } => write!(f, "bad parameter {name} = {value:e}"),
            RecogError::UnknownEntity { kind, index } => write!(f, "{} {index} is not in the body", kind.as_str()),
            RecogError::Direct(e) => write!(f, "direct mapping: {e}"),
            RecogError::ToleranceBelowResolution { tol_m, floor_m } => {
                write!(f, "tolerance {tol_m:e} m below the rounding resolution {floor_m:e} m")
            }
            RecogError::EdgeWithoutCurve { edge } => write!(f, "boundary edge {} has no curve", edge.index()),
            RecogError::TooManyBoundaryEdges { edges, max } => {
                write!(f, "{edges} distinct boundary edges, more than {max}")
            }
            RecogError::Pcurve(e) => write!(f, "pcurves: {e:?}"),
            RecogError::Trim(e) => write!(f, "trim: {e:?}"),
            RecogError::NoSamples => f.write_str("no grid point lies inside the face"),
            RecogError::SurfaceEval { u, v, error } => write!(f, "surface at ({u:e}, {v:e}): {error}"),
            RecogError::CurveEval { edge, t, error } => write!(f, "edge {} at {t:e}: {error}", edge.index()),
            RecogError::NonFinite => f.write_str("a parameter range or grid coordinate overflowed"),
        }
    }
}

impl core::error::Error for RecogError {}

/// Why a candidate was not built.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NotBuilt {
    /// No kept grid point (no edge sample) has a defined normal (tangent).
    NoRegularSample,
    /// The curvature the candidate is placed by is exactly zero.
    ZeroCurvature,
    /// The centre sample is umbilic: no principal directions.
    Umbilic,
    /// The normals or tube centres do not spread enough to place the axis or spine
    /// ([`DEGENERATE_REL`]).
    Degenerate,
    /// GEO.NURBS.ANALYTIC refused the computed placement or sizes.
    Analytic(AnalyticError),
    /// A computed value overflowed.
    NonFinite,
}

impl NotBuilt {
    /// Stable variant name.
    pub fn code(&self) -> &'static str {
        match self {
            NotBuilt::NoRegularSample => "NoRegularSample",
            NotBuilt::ZeroCurvature => "ZeroCurvature",
            NotBuilt::Umbilic => "Umbilic",
            NotBuilt::Degenerate => "Degenerate",
            NotBuilt::Analytic(_) => "Analytic",
            NotBuilt::NonFinite => "NonFinite",
        }
    }
}

/// Outcome of one candidate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CandidateResult {
    /// Built and verified on every sample: the largest distance, the first sample (in sample
    /// order) that reached it, and the resolution the distances are computed at (the larger of
    /// the geometry's [`resolution_floor_m`] and the candidate's own,
    /// `2^-48 (|O|inf + 2 size + max|q|inf)`, [`CANDIDATE_REL`]).
    Built { max_deviation_m: f64, worst_sample: usize, floor_m: f64 },
    /// Not built, with the reason.
    NotBuilt(NotBuilt),
    /// Built, but its resolution exceeds the tolerance (a primitive so large or so far away that
    /// its rounding alone could decide): not verified, never chosen.
    BelowResolution { floor_m: f64 },
    /// Built, but the closed-form inversion of sample `sample` failed.
    Unverifiable { sample: usize, error: AnalyticError },
}

/// One candidate's kind, variant and outcome. Variant 0 places the candidate by `k1`, variant
/// 1 by `k2` (cylinder, cone, torus); plane, sphere, line and circle have variant 0 only.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CandidateOutcome {
    pub kind: NominalKind,
    pub variant: u8,
    pub result: CandidateResult,
}

impl CandidateOutcome {
    fn deviation(&self) -> Option<f64> {
        match self.result {
            CandidateResult::Built { max_deviation_m, .. } => Some(max_deviation_m),
            _ => None,
        }
    }

    fn floor(&self) -> Option<f64> {
        match self.result {
            CandidateResult::Built { floor_m, .. } => Some(floor_m),
            _ => None,
        }
    }
}

/// How many points recognition checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleCounts {
    /// The grid size `n` of a face; `None` for an edge.
    pub grid: Option<u32>,
    /// Grid points considered (`n^2`; 0 for an edge).
    pub grid_points: usize,
    /// Grid points kept (inside the trim).
    pub grid_kept: usize,
    /// Distinct boundary edges sampled (a face), or 1 (an edge).
    pub edges: usize,
    /// Edge points (33 per edge).
    pub edge_points: usize,
}

impl SampleCounts {
    /// Points every built candidate was verified on.
    pub fn checked(&self) -> usize {
        self.grid_kept + self.edge_points
    }
}

/// A recognised NURBS face or edge (REQ-001).
#[derive(Debug, Clone, PartialEq)]
pub struct Recognised {
    element: NominalElement,
    variant: u8,
    samples: SampleCounts,
    outcomes: Vec<CandidateOutcome>,
    tol_m: f64,
    floor_m: f64,
}

impl Recognised {
    /// The element: `method = Recognised`, `max_deviation_m` the measured maximum.
    pub fn element(&self) -> &NominalElement {
        &self.element
    }

    /// The chosen variant of the element's kind.
    pub fn variant(&self) -> u8 {
        self.variant
    }

    /// The sample set the deviation was measured on.
    pub fn samples(&self) -> &SampleCounts {
        &self.samples
    }

    /// Every candidate's outcome, in the fixed order (also those after the chosen one).
    pub fn outcomes(&self) -> &[CandidateOutcome] {
        &self.outcomes
    }

    /// The tolerance the element was accepted against.
    pub fn tol_m(&self) -> f64 {
        self.tol_m
    }

    /// The resolution the chosen candidate's distances are computed at (its `floor_m`, at
    /// least the geometry's [`resolution_floor_m`]).
    pub fn floor_m(&self) -> f64 {
        self.floor_m
    }

    /// The deviation lies within `floor_m` of `tol_m`: the acceptance rests on rounding.
    pub fn near_tolerance(&self) -> bool {
        self.element.max_deviation_m() > self.tol_m - self.floor_m
    }
}

/// A NURBS face or edge that no candidate matches within the tolerance (REQ-002).
#[derive(Debug, Clone, PartialEq)]
pub struct NotRecognised {
    entity: TopologyId,
    best_kind: Option<NominalKind>,
    best_deviation_m: Option<f64>,
    samples: SampleCounts,
    outcomes: Vec<CandidateOutcome>,
    tol_m: f64,
    floor_m: f64,
}

impl NotRecognised {
    /// The face or edge.
    pub fn entity(&self) -> &TopologyId {
        &self.entity
    }

    /// The built candidate with the smallest deviation (ties: earlier in the order), if any
    /// was built.
    pub fn best_kind(&self) -> Option<NominalKind> {
        self.best_kind
    }

    /// Its deviation.
    pub fn best_deviation_m(&self) -> Option<f64> {
        self.best_deviation_m
    }

    /// The sample set.
    pub fn samples(&self) -> &SampleCounts {
        &self.samples
    }

    /// Every candidate's outcome, in the fixed order.
    pub fn outcomes(&self) -> &[CandidateOutcome] {
        &self.outcomes
    }

    /// The tolerance it was judged against.
    pub fn tol_m(&self) -> f64 {
        self.tol_m
    }

    /// The rounding resolution of the geometry ([`resolution_floor_m`]).
    pub fn floor_m(&self) -> f64 {
        self.floor_m
    }

    /// Some built candidate's deviation lies within its own `floor_m` above `tol_m`: the
    /// refusal rests on rounding.
    pub fn near_tolerance(&self) -> bool {
        self.outcomes.iter().any(|o| match (o.deviation(), o.floor()) {
            (Some(d), Some(fl)) => d <= self.tol_m + fl,
            _ => false,
        })
    }
}

/// The result of [`recognise_face`] or [`recognise_edge`].
#[derive(Debug, Clone, PartialEq)]
pub enum Recognition {
    /// Analytic geometry: exactly DIRECT's result (REQ-003).
    Direct(DirectResult),
    /// NURBS geometry recognised (REQ-001).
    Element(Recognised),
    /// NURBS geometry not recognised; no element (REQ-002).
    NotRecognised(NotRecognised),
}

// ---------------------------------------------------------------- vector helpers (pinned order)

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    let s = a[0] * b[0] + a[1] * b[1];
    s + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn div(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] / s, a[1] / s, a[2] / s]
}

fn neg(a: [f64; 3]) -> [f64; 3] {
    [0.0 - a[0], 0.0 - a[1], 0.0 - a[2]]
}

fn finite3(a: [f64; 3]) -> bool {
    a[0].is_finite() && a[1].is_finite() && a[2].is_finite()
}

/// `|a|` as `sqrt(a . a)`.
fn norm(a: [f64; 3]) -> Result<f64, NotBuilt> {
    fid_num::f::sqrt(dot(a, a)).map_err(|_| NotBuilt::NonFinite)
}

/// `a / |a|`; a zero vector is `Degenerate`.
fn unit(a: [f64; 3]) -> Result<[f64; 3], NotBuilt> {
    let l = norm(a)?;
    if l == 0.0 {
        return Err(NotBuilt::Degenerate);
    }
    let u = div(a, l);
    if finite3(u) {
        Ok(u)
    } else {
        Err(NotBuilt::NonFinite)
    }
}

/// `a` with its component along unit `n` removed, normalised.
fn orthonormal(a: [f64; 3], n: [f64; 3]) -> Result<[f64; 3], NotBuilt> {
    unit(sub(a, scale(n, dot(a, n))))
}

fn checked(a: [f64; 3]) -> Result<[f64; 3], NotBuilt> {
    if finite3(a) {
        Ok(a)
    } else {
        Err(NotBuilt::NonFinite)
    }
}

fn analytic<T>(r: Result<T, AnalyticError>) -> Result<T, NotBuilt> {
    r.map_err(NotBuilt::Analytic)
}

fn placement(origin: [f64; 3], axis: [f64; 3], ref_dir: [f64; 3]) -> Result<(Placement, Frame), NotBuilt> {
    let pl = analytic(Placement::new(origin, axis, ref_dir))?;
    Ok((pl, Frame { origin, axis, ref_dir }))
}

fn total_max(a: f64, b: f64) -> Result<f64, RecogError> {
    fid_num::f::total_max(a, b).map_err(|_| RecogError::NonFinite)
}

// ---------------------------------------------------------------- parameters and resolution

fn check_params(params: &RecogParams) -> Result<(), RecogError> {
    if !(params.tol_m.is_finite() && params.tol_m > 0.0) {
        return Err(RecogError::BadParameter { name: "tol_m", value: params.tol_m });
    }
    if !(GRID_MIN..=GRID_MAX).contains(&params.grid) {
        return Err(RecogError::BadParameter { name: "grid", value: f64::from(params.grid) });
    }
    Ok(())
}

/// Largest `|coordinate|` of the control points and the weight ratio `w_max / w_min`.
fn net_size(ctrl: &[[f64; 3]], weights: Option<&[f64]>) -> Result<(f64, f64), RecogError> {
    let mut m = 0.0;
    for c in ctrl {
        for x in c {
            m = total_max(m, x.abs())?;
        }
    }
    let ratio = match weights {
        None => 1.0,
        Some(w) => {
            let (mut lo, mut hi) = (f64::INFINITY, 0.0);
            for &x in w {
                lo = fid_num::f::total_min(lo, x).map_err(|_| RecogError::NonFinite)?;
                hi = total_max(hi, x)?;
            }
            hi / lo
        }
    };
    Ok((m, ratio))
}

fn floor_from(degrees: usize, ratio: f64, size: f64) -> Result<f64, RecogError> {
    let rel = ((RESOLUTION_REL * (degrees as f64 + 2.0)) * ratio) * size;
    total_max(rel, RESOLUTION_ABS_M)
}

/// Rounding resolution of distances measured on a NURBS surface, metres:
/// `max(2^-40 (p_u + p_v + 2) (w_max / w_min) max|P|inf, 1e-290)` (the NURBS evaluation guard of
/// GEO.CAD.TOPO.TRIM, a conservative enlargement [unverified]). Infinite when the weight ratio
/// overflows.
pub fn resolution_floor_m(s: &NurbsSurface) -> Result<f64, RecogError> {
    let (m, ratio) = net_size(s.ctrl(), s.weights())?;
    floor_from(s.degree_u() + s.degree_v(), ratio, m)
}

/// [`resolution_floor_m`] of a NURBS curve: `p + 2` in place of `p_u + p_v + 2`.
pub fn curve_resolution_floor_m(c: &NurbsCurve) -> Result<f64, RecogError> {
    let (m, ratio) = net_size(c.ctrl(), c.weights())?;
    floor_from(c.degree(), ratio, m)
}

fn check_floor(tol_m: f64, floor_m: f64) -> Result<(), RecogError> {
    if tol_m < floor_m {
        Err(RecogError::ToleranceBelowResolution { tol_m, floor_m })
    } else {
        Ok(())
    }
}

/// `lo + (hi - lo) (k / last)`, and `hi` exactly at `k = last`.
fn lerp(lo: f64, hi: f64, k: usize, last: usize) -> Result<f64, RecogError> {
    if k >= last {
        return Ok(hi);
    }
    let w = hi - lo;
    let t = lo + w * (k as f64 / last as f64);
    if w.is_finite() && t.is_finite() {
        Ok(t)
    } else {
        Err(RecogError::NonFinite)
    }
}

// ---------------------------------------------------------------- samples

/// A kept grid point: grid indices, point and (when regular) unit normal.
#[derive(Debug, Clone, Copy)]
struct GridPoint {
    i: usize,
    j: usize,
    u: f64,
    v: f64,
    p: [f64; 3],
    normal: Option<[f64; 3]>,
}

fn surface_eval(s: &NurbsSurface, u: f64, v: f64, order: usize) -> Result<fid_geo_nurbs::SurfaceDerivs, RecogError> {
    s.eval(u, v, order).map_err(|error| RecogError::SurfaceEval { u, v, error })
}

fn curve_point(edge: EdgeIx, def: &CurveDef, t: f64) -> Result<[f64; 3], RecogError> {
    let d = curve_derivs(edge, def, t, 0)?;
    Ok(d.p)
}

fn curve_derivs(edge: EdgeIx, def: &CurveDef, t: f64, order: usize) -> Result<CurveDerivs, RecogError> {
    let r = match (def.as_analytic(), def.as_nurbs()) {
        (Some(c), _) => c.eval(t, order),
        (None, Some(c)) => c.eval(t, order),
        (None, None) => Err(EvalError::Inconsistent),
    };
    r.map_err(|error| RecogError::CurveEval { edge, t, error })
}

/// The 33 points of an edge over its parameter range.
fn edge_points(body: &Body, edge: EdgeIx, out: &mut Vec<[f64; 3]>) -> Result<(), RecogError> {
    let e = body.edge(edge).ok_or(RecogError::UnknownEntity { kind: EntityKind::Edge, index: edge.index() })?;
    let def = e.curve().ok_or(RecogError::EdgeWithoutCurve { edge })?;
    let [t0, t1] = e.param_range();
    for k in 0..SAMPLES_PER_EDGE {
        let t = lerp(t0, t1, k, SAMPLES_PER_EDGE - 1)?;
        out.push(curve_point(edge, def, t)?);
    }
    Ok(())
}

/// Distinct boundary edges of a face, ascending (sorted once: `O(c log c)` in the face's
/// coedge count `c`).
fn boundary_edges(body: &Body, face: FaceIx) -> Result<Vec<EdgeIx>, RecogError> {
    let f = body.face(face).ok_or(RecogError::UnknownEntity { kind: EntityKind::Face, index: face.index() })?;
    let mut edges = Vec::new();
    for &li in f.loops() {
        let lp = body.r#loop(li).ok_or(RecogError::UnknownEntity { kind: EntityKind::Loop, index: li.index() })?;
        for &ci in lp.coedges() {
            let co =
                body.coedge(ci).ok_or(RecogError::UnknownEntity { kind: EntityKind::Coedge, index: ci.index() })?;
            edges.push(co.edge());
        }
    }
    edges.sort_unstable();
    edges.dedup();
    if edges.len() > MAX_BOUNDARY_EDGES {
        return Err(RecogError::TooManyBoundaryEdges { edges: edges.len(), max: MAX_BOUNDARY_EDGES });
    }
    Ok(edges)
}

// ---------------------------------------------------------------- face recognition

/// Recognises one face (REQ-001 to REQ-006). Analytic geometry returns DIRECT's result
/// ([`Recognition::Direct`]); a NURBS face with loops derives the body's pcurves at
/// [`TRIM_BAND_M`] for its trim (use [`recognise_face_with`] to reuse them across faces).
pub fn recognise_face(body: &Body, face: FaceIx, params: RecogParams) -> Result<Recognition, RecogError> {
    check_params(&params)?;
    let f = body.face(face).ok_or(RecogError::UnknownEntity { kind: EntityKind::Face, index: face.index() })?;
    if f.surface().as_nurbs().is_none() || f.loops().is_empty() {
        return recognise_inner(body, None, face, params);
    }
    let pcurves = derive_pcurves(body, TRIM_BAND_M).map_err(RecogError::Pcurve)?;
    recognise_inner(body, Some(&pcurves), face, params)
}

/// [`recognise_face`] with the body's pcurves given (from [`derive_pcurves`]); pcurves of
/// another body are refused by the trim ([`TrimError::Mismatch`]).
pub fn recognise_face_with(
    body: &Body,
    pcurves: &Pcurves,
    face: FaceIx,
    params: RecogParams,
) -> Result<Recognition, RecogError> {
    check_params(&params)?;
    recognise_inner(body, Some(pcurves), face, params)
}

fn recognise_inner(
    body: &Body,
    pcurves: Option<&Pcurves>,
    face: FaceIx,
    params: RecogParams,
) -> Result<Recognition, RecogError> {
    let f = body.face(face).ok_or(RecogError::UnknownEntity { kind: EntityKind::Face, index: face.index() })?;
    let Some(s) = f.surface().as_nurbs() else {
        return Ok(Recognition::Direct(map_face(body, face).map_err(RecogError::Direct)?));
    };
    let floor_m = resolution_floor_m(s)?;
    check_floor(params.tol_m, floor_m)?;
    // The boundary edge count is capped before the trim index or any sample is built.
    let edges = boundary_edges(body, face)?;
    let trim = match (f.loops().is_empty(), pcurves) {
        (true, _) => None,
        (false, Some(pc)) => Some(TrimIndex::build(body, pc, face).map_err(RecogError::Trim)?),
        (false, None) => return Err(RecogError::Trim(TrimError::Mismatch)),
    };
    let n = params.grid as usize;
    let ((u0, u1), (v0, v1)) = s.domain();
    let mut grid = Vec::new();
    for i in 0..n {
        let u = lerp(u0, u1, i, n - 1)?;
        for j in 0..n {
            let v = lerp(v0, v1, j, n - 1)?;
            if let Some(idx) = &trim {
                match classify_uv(idx, u, v, TRIM_BAND_M).map_err(RecogError::Trim)? {
                    TrimClass::Inside | TrimClass::OnBoundary => {}
                    TrimClass::Outside => continue,
                }
            }
            let d = surface_eval(s, u, v, 1)?;
            let normal = match (d.su, d.sv) {
                (Some(su), Some(sv)) => {
                    surface_normal(su, sv).map_err(|error| RecogError::SurfaceEval { u, v, error })?
                }
                _ => None,
            };
            grid.push(GridPoint { i, j, u, v, p: d.p, normal });
        }
    }
    if grid.is_empty() {
        return Err(RecogError::NoSamples);
    }
    let mut edge_pts = Vec::new();
    for &e in &edges {
        edge_points(body, e, &mut edge_pts)?;
    }
    let samples = SampleCounts {
        grid: Some(params.grid),
        grid_points: n * n,
        grid_kept: grid.len(),
        edges: edges.len(),
        edge_points: edge_pts.len(),
    };
    let mut points: Vec<[f64; 3]> = grid.iter().map(|g| g.p).collect();
    points.extend_from_slice(&edge_pts);

    let built = face_candidates(s, &grid, n)?;
    let q_max = points_scale(&points)?;
    let mut outcomes = Vec::new();
    let mut shapes = Vec::new();
    for (kind, variant, c) in built {
        let result = match &c {
            Ok(cand) => {
                let fl = candidate_floor(floor_m, cand.scale_m, q_max)?;
                verify(&points, fl, params.tol_m, |q| cand.surface.invert(q).map(|foot| foot.distance))?
            }
            Err(why) => CandidateResult::NotBuilt(*why),
        };
        outcomes.push(CandidateOutcome { kind, variant, result });
        shapes.push(c.ok());
    }
    let reversed = f.sense() == Sense::Reversed;
    decide(&outcomes, params.tol_m, floor_m, samples, f.id(), |at, dev| {
        let cand = shapes.get(at).copied().flatten().ok_or(RecogError::NonFinite)?;
        let material = if cand.outward != reversed { Material::Outside } else { Material::Inside };
        Ok(NominalElement::recognised(cand.params, Extent::NotDefined, Some(material), f.id().clone(), dev))
    })
}

/// A built surface candidate.
#[derive(Debug, Clone, Copy)]
struct SurfCandidate {
    surface: AnalyticSurface,
    params: NominalParams,
    /// The NURBS natural normal points to the primitive's outer side.
    outward: bool,
    /// `|O|inf + 2 size` (size: radius, major plus minor radius; 0 for a plane).
    scale_m: f64,
}

fn inf_norm(a: [f64; 3]) -> f64 {
    let m = if a[0].abs() < a[1].abs() { a[1].abs() } else { a[0].abs() };
    if m < a[2].abs() {
        a[2].abs()
    } else {
        m
    }
}

fn scale_of(origin: [f64; 3], size: f64) -> f64 {
    inf_norm(origin) + 2.0 * size
}

type Built<T> = Vec<(NominalKind, u8, Result<T, NotBuilt>)>;

/// The centre sample: kept grid point with a normal nearest the domain centre (exact integer
/// distance in grid steps, ties to the lower row-major index; the grid is in row-major order).
fn centre_sample(grid: &[GridPoint], n: usize) -> Option<&GridPoint> {
    let mut best: Option<(u64, &GridPoint)> = None;
    let c = (n as i64) - 1;
    for g in grid.iter().filter(|g| g.normal.is_some()) {
        let di = 2 * (g.i as i64) - c;
        let dj = 2 * (g.j as i64) - c;
        let d = (di * di + dj * dj) as u64;
        if best.is_none_or(|(b, _)| d < b) {
            best = Some((d, g));
        }
    }
    best.map(|(_, g)| g)
}

fn face_candidates(s: &NurbsSurface, grid: &[GridPoint], n: usize) -> Result<Built<SurfCandidate>, RecogError> {
    let order: [(NominalKind, u8); 8] = [
        (NominalKind::Plane, 0),
        (NominalKind::Sphere, 0),
        (NominalKind::Cylinder, 0),
        (NominalKind::Cylinder, 1),
        (NominalKind::Cone, 0),
        (NominalKind::Cone, 1),
        (NominalKind::Torus, 0),
        (NominalKind::Torus, 1),
    ];
    let Some(c) = centre_sample(grid, n) else {
        return Ok(order.iter().map(|&(k, v)| (k, v, Err(NotBuilt::NoRegularSample))).collect());
    };
    let d = surface_eval(s, c.u, c.v, 2)?;
    let curv = match (d.su, d.sv, d.suu, d.suv, d.svv) {
        (Some(su), Some(sv), Some(suu), Some(suv), Some(svv)) => surface_curvature(su, sv, suu, suv, svv)
            .map_err(|error| RecogError::SurfaceEval { u: c.u, v: c.v, error })?,
        _ => None,
    };
    let (Some(curv), Some(su)) = (curv, d.su) else {
        return Ok(order.iter().map(|&(k, v)| (k, v, Err(NotBuilt::NoRegularSample))).collect());
    };
    let p = c.p;
    let mut out = Vec::new();
    for &(kind, variant) in &order {
        let r = match kind {
            NominalKind::Plane => plane(p, &curv, su),
            NominalKind::Sphere => sphere(p, &curv, su),
            NominalKind::Cylinder => cylinder(p, &curv, variant),
            NominalKind::Cone => cone(p, &curv, variant, grid),
            _ => torus(p, &curv, variant, grid),
        };
        out.push((kind, variant, r));
    }
    Ok(out)
}

fn plane(p: [f64; 3], c: &Curvature, su: [f64; 3]) -> Result<SurfCandidate, NotBuilt> {
    let x = orthonormal(su, c.normal)?;
    let (pl, frame) = placement(p, c.normal, x)?;
    Ok(SurfCandidate {
        surface: AnalyticSurface::Plane(Plane::new(pl)),
        params: NominalParams::Plane { frame },
        outward: true,
        scale_m: scale_of(p, 0.0),
    })
}

fn sphere(p: [f64; 3], c: &Curvature, su: [f64; 3]) -> Result<SurfCandidate, NotBuilt> {
    if c.mean == 0.0 {
        return Err(NotBuilt::ZeroCurvature);
    }
    let centre = checked(add(p, div(c.normal, c.mean)))?;
    let radius = 1.0 / c.mean.abs();
    let x = orthonormal(su, c.normal)?;
    let (pl, frame) = placement(centre, c.normal, x)?;
    let sph = analytic(Sphere::new(pl, radius))?;
    Ok(SurfCandidate {
        surface: AnalyticSurface::Sphere(sph),
        params: NominalParams::Sphere { frame, radius },
        outward: c.mean < 0.0,
        scale_m: scale_of(centre, radius),
    })
}

/// `(kv, d_v, d_other)` of a variant; `Umbilic` without principal directions.
fn principal(c: &Curvature, variant: u8) -> Result<(f64, [f64; 3], [f64; 3]), NotBuilt> {
    let (Some(d1), Some(d2)) = (c.d1, c.d2) else { return Err(NotBuilt::Umbilic) };
    Ok(if variant == 0 { (c.k1, d1, d2) } else { (c.k2, d2, d1) })
}

fn cylinder(p: [f64; 3], c: &Curvature, variant: u8) -> Result<SurfCandidate, NotBuilt> {
    let (k, _, axis) = principal(c, variant)?;
    if k == 0.0 {
        return Err(NotBuilt::ZeroCurvature);
    }
    let origin = checked(add(p, div(c.normal, k)))?;
    let radius = 1.0 / k.abs();
    // p - origin = -n / k: the reference direction is -sign(k) n, exactly.
    let x = if k < 0.0 { c.normal } else { neg(c.normal) };
    let (pl, frame) = placement(origin, axis, x)?;
    let cyl = analytic(Cylinder::new(pl, radius))?;
    Ok(SurfCandidate {
        surface: AnalyticSurface::Cylinder(cyl),
        params: NominalParams::Cylinder { frame, radius },
        outward: k < 0.0,
        scale_m: scale_of(origin, radius),
    })
}

/// Index of the maximum of `f` over `items` (first maximum in total order), with its value.
fn argmax<T>(items: &[T], f: impl Fn(&T) -> Result<f64, NotBuilt>) -> Result<Option<(usize, f64)>, NotBuilt> {
    let mut best: Option<(usize, f64)> = None;
    for (i, it) in items.iter().enumerate() {
        let x = f(it)?;
        if !x.is_finite() {
            return Err(NotBuilt::NonFinite);
        }
        if best.is_none_or(|(_, b)| x > b) {
            best = Some((i, x));
        }
    }
    Ok(best)
}

fn cone(p: [f64; 3], c: &Curvature, variant: u8, grid: &[GridPoint]) -> Result<SurfCandidate, NotBuilt> {
    let (k, _, _) = principal(c, variant)?;
    if k == 0.0 {
        return Err(NotBuilt::ZeroCurvature);
    }
    let n = c.normal;
    let a = checked(add(p, div(n, k)))?;
    let normals: Vec<[f64; 3]> = grid.iter().filter_map(|g| g.normal).collect();
    let Some((ia, la2)) = argmax(&normals, |m| Ok(dot(sub(*m, n), sub(*m, n))))? else {
        return Err(NotBuilt::Degenerate);
    };
    let na = sub(normals.get(ia).copied().ok_or(NotBuilt::Degenerate)?, n);
    let la = fid_num::f::sqrt(la2).map_err(|_| NotBuilt::NonFinite)?;
    if la <= DEGENERATE_REL {
        return Err(NotBuilt::Degenerate);
    }
    let Some((ib, _)) = argmax(&normals, |m| {
        let x = cross(na, sub(*m, n));
        Ok(dot(x, x))
    })?
    else {
        return Err(NotBuilt::Degenerate);
    };
    let nb = sub(normals.get(ib).copied().ok_or(NotBuilt::Degenerate)?, n);
    let x = cross(na, nb);
    if norm(x)? <= DEGENERATE_REL * (la * norm(nb)?) {
        return Err(NotBuilt::Degenerate);
    }
    let mut e = unit(x)?;
    // A half-angle at most DEGENERATE_REL (the axis point level with p) is a cylinder.
    let s = dot(sub(a, p), e);
    if s.abs() <= DEGENERATE_REL * norm(sub(a, p))? {
        return Err(NotBuilt::Degenerate);
    }
    if s < 0.0 {
        e = neg(e);
    }
    let sin_a = dot(n, e).abs();
    let cos_a = norm(cross(n, e))?;
    let half_angle = fid_num::f::atan2(sin_a, cos_a).map_err(|_| NotBuilt::NonFinite)?;
    let foot = checked(add(a, scale(e, dot(sub(p, a), e))))?;
    let radial = sub(p, foot);
    let radius = norm(radial)?;
    if radius == 0.0 {
        return Err(NotBuilt::Degenerate);
    }
    let xdir = orthonormal(radial, e)?;
    let (pl, frame) = placement(foot, e, xdir)?;
    let cn = analytic(Cone::new(pl, radius, half_angle))?;
    Ok(SurfCandidate {
        surface: AnalyticSurface::Cone(cn),
        params: NominalParams::Cone { frame, radius, half_angle },
        outward: k < 0.0,
        scale_m: scale_of(foot, radius),
    })
}

fn torus(p: [f64; 3], c: &Curvature, variant: u8, grid: &[GridPoint]) -> Result<SurfCandidate, NotBuilt> {
    let (k, _, _) = principal(c, variant)?;
    if k == 0.0 {
        return Err(NotBuilt::ZeroCurvature);
    }
    let minor = 1.0 / k.abs();
    let c1 = checked(add(p, div(c.normal, k)))?;
    let mut centres = Vec::new();
    for g in grid {
        if let Some(m) = g.normal {
            centres.push(checked(add(g.p, div(m, k)))?);
        }
    }
    let Some((i2, l2)) = argmax(&centres, |q| Ok(dot(sub(*q, c1), sub(*q, c1))))? else {
        return Err(NotBuilt::Degenerate);
    };
    let a = sub(centres.get(i2).copied().ok_or(NotBuilt::Degenerate)?, c1);
    let la = fid_num::f::sqrt(l2).map_err(|_| NotBuilt::NonFinite)?;
    if la <= DEGENERATE_REL * minor {
        return Err(NotBuilt::Degenerate);
    }
    let Some((i3, _)) = argmax(&centres, |q| {
        let x = cross(a, sub(*q, c1));
        Ok(dot(x, x))
    })?
    else {
        return Err(NotBuilt::Degenerate);
    };
    let b = sub(centres.get(i3).copied().ok_or(NotBuilt::Degenerate)?, c1);
    let w = cross(a, b);
    let lw = norm(w)?;
    if lw <= DEGENERATE_REL * (la * norm(b)?) {
        return Err(NotBuilt::Degenerate);
    }
    // Circumcentre: C1 + (|a|^2 (b x w) + |b|^2 (w x a)) / (2 |w|^2).
    let num = add(scale(cross(b, w), dot(a, a)), scale(cross(w, a), dot(b, b)));
    let centre = checked(add(c1, div(num, 2.0 * dot(w, w))))?;
    let axis = unit(w)?;
    let spoke = sub(c1, centre);
    let major = norm(spoke)?;
    let xdir = orthonormal(spoke, axis)?;
    let (pl, frame) = placement(centre, axis, xdir)?;
    let t = analytic(Torus::new(pl, major, minor))?;
    Ok(SurfCandidate {
        surface: AnalyticSurface::Torus(t),
        params: NominalParams::Torus { frame, major_radius: major, minor_radius: minor },
        outward: k < 0.0,
        scale_m: scale_of(centre, major + minor),
    })
}

/// Largest |coordinate| over the sample points.
fn points_scale(points: &[[f64; 3]]) -> Result<f64, RecogError> {
    let mut m = 0.0;
    for q in points {
        m = total_max(m, inf_norm(*q))?;
    }
    Ok(m)
}

/// The candidate's resolution: the geometry floor or `2^-48 (scale + max|q|inf)`, whichever is
/// larger.
fn candidate_floor(geometry_floor_m: f64, scale_m: f64, q_max: f64) -> Result<f64, RecogError> {
    total_max(geometry_floor_m, CANDIDATE_REL * (scale_m + q_max))
}

/// Largest distance over `points` (total order; the first sample reaching it); a candidate
/// whose resolution exceeds `tol_m` is not verified.
fn verify(
    points: &[[f64; 3]],
    floor_m: f64,
    tol_m: f64,
    dist: impl Fn([f64; 3]) -> Result<f64, AnalyticError>,
) -> Result<CandidateResult, RecogError> {
    if floor_m > tol_m {
        return Ok(CandidateResult::BelowResolution { floor_m });
    }
    let mut worst: Option<(usize, f64)> = None;
    for (i, &q) in points.iter().enumerate() {
        let d = match dist(q) {
            Ok(d) => d,
            Err(error) => return Ok(CandidateResult::Unverifiable { sample: i, error }),
        };
        let bigger = match worst {
            None => true,
            Some((_, w)) => total_max(w, d)? != w,
        };
        if bigger {
            worst = Some((i, d));
        }
    }
    Ok(match worst {
        Some((worst_sample, max_deviation_m)) => CandidateResult::Built { max_deviation_m, worst_sample, floor_m },
        None => CandidateResult::NotBuilt(NotBuilt::NoRegularSample),
    })
}

/// The choice of REQ-001/002/004 over the outcomes in the fixed order; `make(i, dev)` builds the
/// element of outcome `i`.
fn decide(
    outcomes: &[CandidateOutcome],
    tol_m: f64,
    floor_m: f64,
    samples: SampleCounts,
    entity: &TopologyId,
    make: impl Fn(usize, f64) -> Result<NominalElement, RecogError>,
) -> Result<Recognition, RecogError> {
    // Kinds in order of first appearance; per kind the best variant (smaller deviation, ties
    // to the earlier variant).
    let mut kinds: Vec<(NominalKind, Option<(usize, f64)>)> = Vec::new();
    for (i, o) in outcomes.iter().enumerate() {
        let slot = match kinds.iter().position(|(k, _)| *k == o.kind) {
            Some(at) => at,
            None => {
                kinds.push((o.kind, None));
                kinds.len() - 1
            }
        };
        if let (Some(d), Some(entry)) = (o.deviation(), kinds.get_mut(slot)) {
            if entry.1.is_none_or(|(_, b)| d < b) {
                entry.1 = Some((i, d));
            }
        }
    }
    for (_, best) in &kinds {
        if let Some((i, d)) = *best {
            if d <= tol_m {
                let chosen = outcomes.get(i);
                let variant = chosen.map(|o| o.variant).unwrap_or(0);
                let chosen_floor = chosen.and_then(CandidateOutcome::floor).unwrap_or(floor_m);
                return Ok(Recognition::Element(Recognised {
                    element: make(i, d)?,
                    variant,
                    samples,
                    outcomes: outcomes.to_vec(),
                    tol_m,
                    floor_m: chosen_floor,
                }));
            }
        }
    }
    let mut best: Option<(NominalKind, f64)> = None;
    for o in outcomes {
        if let Some(d) = o.deviation() {
            if best.is_none_or(|(_, b)| d < b) {
                best = Some((o.kind, d));
            }
        }
    }
    Ok(Recognition::NotRecognised(NotRecognised {
        entity: entity.clone(),
        best_kind: best.map(|b| b.0),
        best_deviation_m: best.map(|b| b.1),
        samples,
        outcomes: outcomes.to_vec(),
        tol_m,
        floor_m,
    }))
}

// ---------------------------------------------------------------- edge recognition

/// A built curve candidate.
#[derive(Debug, Clone, Copy)]
enum CurveCandidate {
    Line(Line, Frame),
    Circle(Circle, Frame, f64),
}

impl CurveCandidate {
    fn distance(&self, q: [f64; 3]) -> Result<f64, AnalyticError> {
        match self {
            CurveCandidate::Line(l, _) => l.invert(q).map(|f| f.distance),
            CurveCandidate::Circle(c, _, _) => c.invert(q).map(|f| f.distance),
        }
    }

    fn scale_m(&self) -> f64 {
        match self {
            CurveCandidate::Line(_, frame) => scale_of(frame.origin, 0.0),
            CurveCandidate::Circle(_, frame, radius) => scale_of(frame.origin, *radius),
        }
    }

    fn params(&self) -> NominalParams {
        match *self {
            CurveCandidate::Line(_, frame) => NominalParams::Line { frame },
            CurveCandidate::Circle(_, frame, radius) => NominalParams::Circle { frame, radius },
        }
    }
}

/// Recognises one edge (REQ-001 to REQ-006). An analytic edge, or an edge without a curve,
/// returns exactly DIRECT's result or error ([`Recognition::Direct`], [`RecogError::Direct`]).
pub fn recognise_edge(body: &Body, edge: EdgeIx, params: RecogParams) -> Result<Recognition, RecogError> {
    check_params(&params)?;
    let e = body.edge(edge).ok_or(RecogError::UnknownEntity { kind: EntityKind::Edge, index: edge.index() })?;
    let Some(c) = e.curve().and_then(CurveDef::as_nurbs) else {
        return Ok(Recognition::Direct(map_edge(body, edge).map_err(RecogError::Direct)?));
    };
    let floor_m = curve_resolution_floor_m(c)?;
    check_floor(params.tol_m, floor_m)?;
    let [t0, t1] = e.param_range();
    let mut ts = Vec::with_capacity(SAMPLES_PER_EDGE);
    let mut points = Vec::with_capacity(SAMPLES_PER_EDGE);
    for k in 0..SAMPLES_PER_EDGE {
        let t = lerp(t0, t1, k, SAMPLES_PER_EDGE - 1)?;
        ts.push(t);
        points.push(c.eval(t, 0).map_err(|error| RecogError::CurveEval { edge, t, error })?.p);
    }
    let samples = SampleCounts { grid: None, grid_points: 0, grid_kept: 0, edges: 1, edge_points: points.len() };
    let mid = SAMPLES_PER_EDGE / 2;
    // Nearest sample to the middle with C' != 0: 16, 15, 17, 14, 18, ...
    let mut derivs = None;
    for step in 0..SAMPLES_PER_EDGE {
        let k = if step % 2 == 1 { mid.checked_sub(step.div_ceil(2)) } else { mid.checked_add(step / 2) };
        let Some(&t) = k.and_then(|k| ts.get(k)) else { continue };
        let d = c.eval(t, 2).map_err(|error| RecogError::CurveEval { edge, t, error })?;
        if let (Some(d1), Some(d2)) = (d.d1, d.d2) {
            if dot(d1, d1) > 0.0 {
                derivs = Some((d.p, d1, d2));
                break;
            }
        }
    }
    let built: Built<CurveCandidate> = match derivs {
        None => vec![
            (NominalKind::Line, 0, Err(NotBuilt::NoRegularSample)),
            (NominalKind::Circle, 0, Err(NotBuilt::NoRegularSample)),
        ],
        Some((p, d1, d2)) => {
            vec![(NominalKind::Line, 0, line_candidate(p, d1)), (NominalKind::Circle, 0, circle_candidate(p, d1, d2))]
        }
    };
    let q_max = points_scale(&points)?;
    let mut outcomes = Vec::new();
    let mut shapes = Vec::new();
    for (kind, variant, cand) in built {
        let result = match &cand {
            Ok(cc) => {
                let fl = candidate_floor(floor_m, cc.scale_m(), q_max)?;
                verify(&points, fl, params.tol_m, |q| cc.distance(q))?
            }
            Err(why) => CandidateResult::NotBuilt(*why),
        };
        outcomes.push(CandidateOutcome { kind, variant, result });
        shapes.push(cand.ok());
    }
    decide(&outcomes, params.tol_m, floor_m, samples, e.id(), |at, dev| {
        let cand = shapes.get(at).copied().flatten().ok_or(RecogError::NonFinite)?;
        Ok(NominalElement::recognised(cand.params(), Extent::NotDefined, None, e.id().clone(), dev))
    })
}

/// A unit vector orthogonal to unit `t`: the coordinate axis least aligned with `t` (ties to
/// the lower axis) with its `t` component removed.
fn perpendicular(t: [f64; 3]) -> Result<[f64; 3], NotBuilt> {
    let mut k = 0;
    let mut least = t[0].abs();
    for (i, x) in t.iter().enumerate().skip(1) {
        if x.abs() < least {
            k = i;
            least = x.abs();
        }
    }
    let ek: [f64; 3] = core::array::from_fn(|i| if i == k { 1.0 } else { 0.0 });
    orthonormal(ek, t)
}

fn line_candidate(p: [f64; 3], d1: [f64; 3]) -> Result<CurveCandidate, NotBuilt> {
    let t = unit(d1)?;
    let (pl, frame) = placement(p, perpendicular(t)?, t)?;
    Ok(CurveCandidate::Line(Line::new(pl), frame))
}

fn circle_candidate(p: [f64; 3], d1: [f64; 3], d2: [f64; 3]) -> Result<CurveCandidate, NotBuilt> {
    let t = unit(d1)?;
    let perp = sub(d2, scale(t, dot(d2, t)));
    let lp = norm(perp)?;
    if lp == 0.0 {
        return Err(NotBuilt::ZeroCurvature);
    }
    let kappa = lp / dot(d1, d1);
    let nrm = unit(perp)?;
    let radius = 1.0 / kappa;
    let centre = checked(add(p, scale(nrm, radius)))?;
    let axis = unit(cross(t, nrm))?;
    let (pl, frame) = placement(centre, axis, neg(nrm))?;
    let circ = analytic(Circle::new(pl, radius))?;
    Ok(CurveCandidate::Circle(circ, frame, radius))
}
