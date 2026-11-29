//! Recognition of NURBS-encoded primitives. Spec node `GEO.CAD.NOMINAL.RECOG`.
//!
//! [`recognise_face`] and [`recognise_edge`] are the single entry point for nominal elements:
//! analytic geometry goes to `GEO.CAD.NOMINAL.DIRECT` and comes back unchanged as
//! [`Recognition::Direct`] (REQ-003); NURBS geometry is recognised here. [`Recogniser`] derives
//! the body's pcurves once for many faces.
//!
//! # Parameters (REQ-006)
//!
//! [`RecogParams`]: the tolerance `tol_m` (default [`RECOG_TOL_M`] = 1e-7 m [unverified]) must be
//! finite and positive and the grid size `grid` (default [`DEFAULT_GRID`] = 17 [unverified]) in
//! `3..=129`, else [`RecogError::BadParameter`]. They are checked before anything else, in the
//! order `tol_m` then `grid` (so both bad gives `BadParameter { name: "tol_m", .. }`), and an
//! analytic face with a bad parameter is refused too.
//!
//! # Samples (REQ-005: a fixed set for a given face and grid size)
//!
//! - **Grid:** `u_i = u0 + ((u1 - u0) i) / (n - 1)` (`u_{n-1} = u1`), the same in `v`, over the
//!   NURBS surface's domain, in row-major order (`i` over `u`, then `j` over `v`). A parameter is
//!   kept when `GEO.CAD.TOPO.TRIM` classifies it `Inside` or `OnBoundary` with the fixed band
//!   [`SAMPLE_BAND_M`] (the TOPO default `1e-8` m, never the recognition tolerance, so the set
//!   does not depend on `tol_m`); the pcurves are `derive_pcurves(body, SAMPLE_BAND_M)`.
//! - **Edges:** every distinct edge of the face's loops (ascending edge index), at the
//!   [`EDGE_SAMPLES`] = 33 parameters `t0 + ((t1 - t0) k) / 32` of its recorded range
//!   (`k = 32`: `t1`). These points are evaluated on the edge curve, not on the surface.
//! - **Centre:** candidates are built from the kept grid sample nearest the centre of the
//!   normalised parameter square (squared index distance `(2i - (n - 1))^2 + (2j - (n - 1))^2`,
//!   exact in integers); equal distances take the first in row-major order and are reported
//!   ([`TieNote::CentreSample`]).
//!
//! # Candidates (REQ-004: plane, sphere, cylinder, cone, torus, first that passes wins)
//!
//! At the centre sample `p` with unit normal `n = Su x Sv / |Su x Sv|` and principal curvatures
//! (GEO.NURBS.EVAL, signed against `n`): the centre of normal curvature `k` is `p + n / k`.
//! For the cylinder and cone the *ruling* is the principal direction of smaller `|k|` and the
//! other the *circumferential* direction; `|k1| == |k2|` takes `k1` as the smaller and is
//! reported ([`TieNote::PrincipalMagnitude`]). On a torus neither magnitude identifies the tube
//! direction (on the inner side, where `R < 2 r |cos v|`, the circumferential curvature is the
//! larger, and at the top of the tube it is zero), so the torus is tried twice, in the fixed
//! order [`TubeChoice::Larger`] then [`TubeChoice::Smaller`] (the tube direction taken as the one
//! of larger, then of smaller `|k|`), each a reported candidate.
//!
//! - **plane:** origin `p`, axis `n`, reference direction `Su` made orthogonal to `n`.
//! - **sphere:** centre `p + n / H` (`H` the mean curvature), radius `1 / |H|`; the placement
//!   axis is `Su` made orthogonal to `n`, so `p` lies on the candidate's equator (never at a
//!   pole, where the parameterisation is degenerate).
//! - **cylinder:** axis along the ruling through `p + n / k` (`k` the larger), radius `1 / |k|`.
//! - **cone:** a second kept grid sample, the one whose circumferential direction makes the
//!   largest angle with the centre's (largest `|c0 x c1|`, ties reported); the axis is
//!   `c0 x c1` normalised, the apex the midpoint of the closest points of the two rulings, the
//!   axis turned to point from the apex to `p`, the half-angle `atan2(|r x a|, |r . a|)` of the
//!   centre's ruling `r`; placement origin at the apex, radius 0.
//! - **torus (each tube choice):** at the centre the tube curvature `k_t` and the other
//!   (circumferential) direction `c0`; minor radius `1 / |k_t|`. The tube curvature is the same
//!   everywhere on a torus, so at every other kept sample the tube is the principal curvature
//!   nearer to `k_t` (a sample with both equally near is not used) and `c` the other direction;
//!   the second sample is the one with the largest `|c0 x c1|` (ties reported). The axis is
//!   `c0 x c1` normalised; the tube centres `m0 = p0 + n0 / k_t`, `m1 = p1 + n1 / k_t1` lie on
//!   the spine circle, whose radial lines there run along `a x c0` and `a x c1`: the torus centre
//!   is the midpoint of their closest points, and the major radius the distance from `m0` to the
//!   axis. No circumferential curvature is divided by, so the top of the tube is no special
//!   case.
//! - **edges (`recognise_edge`):** line, then circle, from the middle sample (`k = 16`): the line
//!   through it along the unit tangent; the circle with centre `p + N / kappa` (`N` the unit
//!   principal normal, `kappa = |C' x C''| / |C'|^3`), axis `T x N`, radius `1 / kappa`.
//!
//! A candidate that cannot be built (degenerate or umbilic centre, a zero curvature, no second
//! sample, parallel rulings or radial lines, or a shape GEO.NURBS.ANALYTIC refuses) is recorded
//! as [`Trial::Skipped`] with its [`Skip`] reason, never silently dropped.
//!
//! # Verification (REQ-001, REQ-002)
//!
//! Every sample is inverted on the candidate in closed form (GEO.NURBS.ANALYTIC `invert`) and
//! its distance taken; the candidate's deviation is the largest (total order; the first such
//! sample is named and equal maxima are reported, [`TieNote::WorstSample`]). It passes when
//! `deviation + guard <= tol_m`, where the guard bounds the rounding between the computed and
//! the true distances [unverified for the NURBS part]: `2^-40 (p_u + p_v + 2) (w_max / w_min) S`
//! for evaluating the samples (the GEO.CAD.TOPO.TRIM convention; degrees and weights the
//! largest of the surface and its NURBS boundary edges, `S` the largest `|coordinate|` of any
//! sample or analytic boundary edge magnitude) plus `2^-44 (S + C)` for the inversion (`C` the
//! candidate's `|origin|` plus its sizes). A true deviation within the guard below `tol_m` is
//! therefore reported as not recognised: no approximate primitive is ever returned.
//!
//! `Recognised` is a claim about the sample set only: the deviation is the computed maximum
//! **at the samples**, and nothing bounds the surface between samples, where it may deviate
//! more. The accepted element has `method = Recognised`, the deviation, its sources and
//! `Extent::NotDefined` (this leaf computes no extent). Its material side follows the face
//! sense as in DIRECT, with the NURBS normal at the centre compared with the candidate's outward
//! normal at the centre's foot. The first candidate within the tolerance ends the search
//! (REQ-004): if its material side cannot be decided (the normals exactly perpendicular, or the
//! candidate's normal undefined) the result is [`Recognition::NotRecognised`] with
//! [`Skip::MaterialUndecided`] for it and every later candidate `NotTried`, never a later kind.
//! When nothing passes, [`Recognition::NotRecognised`] names the candidate with the smallest
//! verified deviation (earliest on equality, reported) and returns no element.
//!
//! # Bounds and determinism (REQ-005, D0, KNP-1)
//!
//! At most `129^2` grid samples are stored; edge samples are streamed (evaluated again for each
//! candidate), so memory does not grow with the number of edges; the work is
//! `O(6 (n^2 + 33 E))` evaluations and inversions (six candidates), plus one TRIM
//! classification per grid sample and one curvature per grid sample for each second-sample
//! search (cone, two tori). Binary64 `+ - * /` one operation at a time (no FMA), `sqrt`, `hypot`, `atan2` from
//! `fid_num`, total-order comparisons, vectors only, every loop bounded. Nothing panics.

use core::fmt;

use fid_geo_nurbs::{
    curve_geometry, surface_curvature, AnalyticCurve, AnalyticError, AnalyticSurface, Circle, Cone, Curvature, Curve,
    CurveDerivs, Cylinder, EvalError, Line, NurbsCurve, NurbsSurface, Placement, Plane, Sphere, Surface, SurfaceDerivs,
    Torus,
};

use super::direct::{map_edge, map_face, DirectError};
use super::types::{DirectResult, Material, NominalElement, NominalKind, NominalParams};
use crate::topo::{
    classify_uv, derive_pcurves, Body, CurveDef, EdgeIx, EntityKind, Face, FaceIx, Frame, PcurveError, Pcurves, Sense,
    TopologyId, TrimClass, TrimError, TrimIndex, DEFAULT_TOL_M,
};

/// Default recognition tolerance, metres [unverified: needs evidence from STEP corpora].
pub const RECOG_TOL_M: f64 = 1e-7;
/// Default grid size `n` (an `n x n` grid) [unverified].
pub const DEFAULT_GRID: u32 = 17;
/// Smallest allowed grid size.
pub const MIN_GRID: u32 = 3;
/// Largest allowed grid size.
pub const MAX_GRID: u32 = 129;
/// Samples per boundary edge (and per recognised edge).
pub const EDGE_SAMPLES: u32 = 33;
/// Fixed TRIM band (and pcurve derivation tolerance) of the sample set, metres.
pub const SAMPLE_BAND_M: f64 = DEFAULT_TOL_M;
/// `2^-40`: evaluation part of the guard.
const EVAL_GUARD: f64 = 1.0 / 1_099_511_627_776.0;
/// `2^-44`: inversion part of the guard.
const INVERT_GUARD: f64 = 1.0 / 17_592_186_044_416.0;

// ---------------------------------------------------------------- public types

/// Recognition parameters (REQ-006).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RecogParams {
    /// Recognition tolerance, metres: finite and positive.
    pub tol_m: f64,
    /// Grid size `n` of the `n x n` face grid, in `3..=129`.
    pub grid: u32,
}

impl Default for RecogParams {
    fn default() -> Self {
        RecogParams { tol_m: RECOG_TOL_M, grid: DEFAULT_GRID }
    }
}

/// One sample: a grid parameter `(i, j)` or parameter `k` (of 33) of an edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SampleRef {
    Grid { i: u32, j: u32 },
    Edge { edge: EdgeIx, k: u32 },
}

/// Why a candidate was not built or not accepted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Skip {
    /// The centre sample has no normal (degenerate) or no curvature.
    CentreDegenerate,
    /// A curvature the candidate needs is exactly zero (sphere: the mean curvature; cylinder,
    /// cone: the circumferential one; torus: either; circle: the curve's).
    ZeroCurvature,
    /// The centre is an umbilic point: no principal directions.
    Umbilic,
    /// No other kept grid sample has a circumferential direction at a non-zero angle to the
    /// centre's (cone, torus).
    NoSecondSample,
    /// The two rulings of the cone (or the two radial lines of the torus) are parallel.
    ParallelRulings,
    /// A vector the construction normalises is zero.
    ZeroVector,
    /// GEO.NURBS.ANALYTIC refused the candidate's placement or sizes.
    Shape(AnalyticError),
    /// A sample could not be inverted on the candidate.
    Inversion { sample: SampleRef, error: AnalyticError },
    /// The candidate passed with this deviation, but its outward normal at the centre's foot is
    /// exactly perpendicular to the face normal (or undefined), so the material side is unknown.
    MaterialUndecided { max_deviation_m: f64 },
    /// An intermediate overflowed.
    NonFinite,
}

/// What happened to one candidate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Trial {
    /// Every sample was inverted. `within_tol` is `max_deviation_m + guard_m <= tol_m`.
    Verified {
        max_deviation_m: f64,
        worst: SampleRef,
        guard_m: f64,
        within_tol: bool,
    },
    Skipped(Skip),
    /// An earlier candidate was within the tolerance (accepted, or ending the search with
    /// [`Skip::MaterialUndecided`]).
    NotTried,
}

/// Which principal direction a torus candidate takes as the tube direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TubeChoice {
    /// The principal direction of larger `|k|` (the outer side of a torus).
    Larger,
    /// The principal direction of smaller `|k|` (the inner side where `R < 2 r |cos v|`).
    Smaller,
}

/// One candidate kind and its outcome, in the fixed order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CandidateTrial {
    pub kind: NominalKind,
    pub trial: Trial,
    /// The second sample a cone or torus was built from.
    pub second: Option<SampleRef>,
    /// For a torus, which principal direction was taken as the tube.
    pub tube: Option<TubeChoice>,
}

/// A tie that was broken by a fixed rule.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TieNote {
    /// `count` kept samples were equally near the domain centre; the first in row-major order
    /// was used.
    CentreSample { count: usize },
    /// `|k1| == |k2|` at the centre; `k1`'s direction was taken as the ruling (smaller `|k|`).
    PrincipalMagnitude,
    /// `count` samples gave the largest angle for `kind`'s second sample; the first was used.
    SecondSample { kind: NominalKind, count: usize },
    /// `count` samples had `kind`'s largest deviation; the first was named.
    WorstSample { kind: NominalKind, count: usize },
    /// `count` candidates had the smallest deviation; the earliest was named best.
    BestDeviation { count: usize },
}

/// What recognition sampled and tried.
#[derive(Debug, Clone, PartialEq)]
pub struct RecogReport {
    pub tol_m: f64,
    /// Grid size `n` (`None` for an edge).
    pub grid: Option<u32>,
    /// Grid samples kept (Inside or OnBoundary).
    pub grid_samples: usize,
    /// Grid samples classified Outside and not used.
    pub grid_outside: usize,
    /// Edge samples (33 per distinct boundary edge, or 33 for an edge).
    pub edge_samples: usize,
    /// The sample the candidates were built from.
    pub centre: Option<SampleRef>,
    /// Every candidate in the fixed order.
    pub candidates: Vec<CandidateTrial>,
    pub ties: Vec<TieNote>,
}

/// The outcome of recognising one face or edge.
#[derive(Debug, Clone, PartialEq)]
pub enum Recognition {
    /// The geometry is analytic (or the edge has no curve): GEO.CAD.NOMINAL.DIRECT's result,
    /// unchanged (REQ-003).
    Direct(DirectResult),
    /// A NURBS face or edge matched `element.kind()` within the tolerance at every sample
    /// (`element.method() == Recognised`, REQ-001).
    Recognised { element: NominalElement, report: RecogReport },
    /// No candidate passed (REQ-002); no element. `best_kind` and `best_deviation_m` are the
    /// verified candidate with the smallest deviation, `None` when no candidate could be
    /// verified (every one skipped, with reasons in the report).
    NotRecognised {
        entity: TopologyId,
        best_kind: Option<NominalKind>,
        best_deviation_m: Option<f64>,
        report: RecogReport,
    },
}

/// Why recognition was refused.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RecogError {
    /// REQ-006: `tol_m` not finite and positive, or `grid` outside `3..=129`.
    BadParameter { name: &'static str, value: f64 },
    /// The index is not in this body.
    UnknownEntity { kind: EntityKind, index: usize },
    /// DIRECT refused the analytic geometry (its error, unchanged).
    Direct(DirectError),
    /// Pcurve derivation failed.
    Pcurve(PcurveError),
    /// The face's trimming could not be built or a grid sample not classified.
    Trim(TrimError),
    /// The surface could not be evaluated at grid sample `(i, j)`.
    SurfaceEval { i: u32, j: u32, error: EvalError },
    /// A boundary edge has no curve, so its samples cannot be taken.
    EdgeWithoutCurve { edge: EdgeIx },
    /// The edge curve could not be evaluated at sample `k`.
    EdgeEval { edge: EdgeIx, k: u32, error: EvalError },
    /// No sample is left to verify against.
    NoSamples,
    /// A guard or magnitude overflowed.
    NonFinite,
}

impl RecogError {
    /// Stable variant name.
    pub fn code(&self) -> &'static str {
        match self {
            RecogError::BadParameter { .. } => "BadParameter",
            RecogError::UnknownEntity { .. } => "UnknownEntity",
            RecogError::Direct(_) => "Direct",
            RecogError::Pcurve(_) => "Pcurve",
            RecogError::Trim(_) => "Trim",
            RecogError::SurfaceEval { .. } => "SurfaceEval",
            RecogError::EdgeWithoutCurve { .. } => "EdgeWithoutCurve",
            RecogError::EdgeEval { .. } => "EdgeEval",
            RecogError::NoSamples => "NoSamples",
            RecogError::NonFinite => "NonFinite",
        }
    }
}

impl fmt::Display for RecogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RecogError::BadParameter { name, value } => write!(f, "bad parameter {name} = {value}"),
            RecogError::UnknownEntity { kind, index } => write!(f, "{} {index} is not in the body", kind.as_str()),
            RecogError::Direct(e) => write!(f, "direct mapping: {e}"),
            RecogError::Pcurve(e) => write!(f, "pcurves: {e:?}"),
            RecogError::Trim(e) => write!(f, "trimming: {e}"),
            RecogError::SurfaceEval { i, j, error } => write!(f, "surface evaluation at grid ({i}, {j}): {error}"),
            RecogError::EdgeWithoutCurve { edge } => write!(f, "boundary edge {} has no curve", edge.index()),
            RecogError::EdgeEval { edge, k, error } => {
                write!(f, "edge {} evaluation at sample {k}: {error}", edge.index())
            }
            RecogError::NoSamples => f.write_str("no sample to verify against"),
            RecogError::NonFinite => f.write_str("a guard or magnitude overflowed"),
        }
    }
}

impl core::error::Error for RecogError {}

// ---------------------------------------------------------------- entry points

/// Recognises faces of one body, deriving its pcurves once (at [`SAMPLE_BAND_M`]).
#[derive(Debug, Clone)]
pub struct Recogniser<'a> {
    body: &'a Body,
    pcurves: Pcurves,
}

impl<'a> Recogniser<'a> {
    /// Derives the pcurves of `body` at [`SAMPLE_BAND_M`].
    pub fn new(body: &'a Body) -> Result<Recogniser<'a>, RecogError> {
        let pcurves = derive_pcurves(body, SAMPLE_BAND_M).map_err(RecogError::Pcurve)?;
        Ok(Recogniser { body, pcurves })
    }

    /// [`recognise_face`] with the stored pcurves.
    pub fn recognise_face(&self, face: FaceIx, params: RecogParams) -> Result<Recognition, RecogError> {
        check_params(params)?;
        let f =
            self.body.face(face).ok_or(RecogError::UnknownEntity { kind: EntityKind::Face, index: face.index() })?;
        match f.surface().as_nurbs() {
            None => map_face(self.body, face).map(Recognition::Direct).map_err(RecogError::Direct),
            Some(s) => nurbs_face(self.body, &self.pcurves, face, f, s, params),
        }
    }
}

/// Recognises one face (module documentation). Analytic faces return DIRECT's result; NURBS
/// faces derive the body's pcurves first (use [`Recogniser`] for many faces).
pub fn recognise_face(body: &Body, face: FaceIx, params: RecogParams) -> Result<Recognition, RecogError> {
    check_params(params)?;
    let f = body.face(face).ok_or(RecogError::UnknownEntity { kind: EntityKind::Face, index: face.index() })?;
    match f.surface().as_nurbs() {
        None => map_face(body, face).map(Recognition::Direct).map_err(RecogError::Direct),
        Some(s) => {
            let pcurves = derive_pcurves(body, SAMPLE_BAND_M).map_err(RecogError::Pcurve)?;
            nurbs_face(body, &pcurves, face, f, s, params)
        }
    }
}

/// Recognises one edge as a line or circle (module documentation). An edge with analytic
/// geometry or none returns DIRECT's result (or its error).
pub fn recognise_edge(body: &Body, edge: EdgeIx, tol_m: f64) -> Result<Recognition, RecogError> {
    check_tol(tol_m)?;
    let e = body.edge(edge).ok_or(RecogError::UnknownEntity { kind: EntityKind::Edge, index: edge.index() })?;
    let Some(c) = e.curve().and_then(CurveDef::as_nurbs) else {
        return map_edge(body, edge).map(Recognition::Direct).map_err(RecogError::Direct);
    };
    nurbs_edge(edge, e.id(), c, e.param_range(), tol_m)
}

fn check_tol(tol_m: f64) -> Result<(), RecogError> {
    if tol_m.is_finite() && tol_m > 0.0 {
        Ok(())
    } else {
        Err(RecogError::BadParameter { name: "tol_m", value: tol_m })
    }
}

fn check_params(p: RecogParams) -> Result<(), RecogError> {
    check_tol(p.tol_m)?;
    if (MIN_GRID..=MAX_GRID).contains(&p.grid) {
        Ok(())
    } else {
        Err(RecogError::BadParameter { name: "grid", value: f64::from(p.grid) })
    }
}

// ---------------------------------------------------------------- vectors (pinned order)

type V3 = [f64; 3];

/// `(a0 b0 + a1 b1) + a2 b2`.
fn dot(a: V3, b: V3) -> f64 {
    let s = a[0] * b[0] + a[1] * b[1];
    s + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// `a + s b`, one product and one sum per component.
fn add_scaled(a: V3, s: f64, b: V3) -> V3 {
    [a[0] + s * b[0], a[1] + s * b[1], a[2] + s * b[2]]
}

fn finite3(a: V3) -> bool {
    a[0].is_finite() && a[1].is_finite() && a[2].is_finite()
}

/// `|a|` as `hypot(hypot(a0, a1), a2)`.
fn norm(a: V3) -> Result<f64, Skip> {
    let h = fid_num::f::hypot(a[0], a[1]).map_err(|_| Skip::NonFinite)?;
    fid_num::f::hypot(h, a[2]).map_err(|_| Skip::NonFinite)
}

fn unit(a: V3) -> Result<V3, Skip> {
    let l = norm(a)?;
    if l == 0.0 {
        return Err(Skip::ZeroVector);
    }
    let u = [a[0] / l, a[1] / l, a[2] / l];
    if finite3(u) {
        Ok(u)
    } else {
        Err(Skip::NonFinite)
    }
}

/// `max |a_k|`.
fn inf_norm(a: V3) -> f64 {
    let mut m = a[0].abs();
    for x in [a[1].abs(), a[2].abs()] {
        if x > m {
            m = x;
        }
    }
    m
}

/// Larger of two finite non-negative magnitudes (no `f64::max`).
fn larger(a: f64, b: f64) -> f64 {
    if b > a {
        b
    } else {
        a
    }
}

/// Unit `hint` made orthogonal to the unit `axis`.
fn orthogonal(axis: V3, hint: V3) -> Result<V3, Skip> {
    let h = add_scaled(hint, 0.0 - dot(hint, axis), axis);
    unit(h)
}

/// A frame (origin, unit axis, reference direction from `hint`) and its placement.
fn frame(origin: V3, axis: V3, hint: V3) -> Result<(Frame, Placement), Skip> {
    if !finite3(origin) {
        return Err(Skip::NonFinite);
    }
    let ref_dir = orthogonal(axis, hint)?;
    let pl = Placement::new(origin, axis, ref_dir).map_err(Skip::Shape)?;
    Ok((Frame { origin, axis, ref_dir }, pl))
}

/// `p + n / k`.
fn centre_of(p: V3, n: V3, k: f64) -> Result<V3, Skip> {
    if k == 0.0 {
        return Err(Skip::ZeroCurvature);
    }
    let c = [p[0] + n[0] / k, p[1] + n[1] / k, p[2] + n[2] / k];
    if finite3(c) {
        Ok(c)
    } else {
        Err(Skip::NonFinite)
    }
}

/// `1 / |k|`.
fn radius_of(k: f64) -> Result<f64, Skip> {
    if k == 0.0 {
        return Err(Skip::ZeroCurvature);
    }
    let r = 1.0 / k.abs();
    if r.is_finite() {
        Ok(r)
    } else {
        Err(Skip::NonFinite)
    }
}

// ---------------------------------------------------------------- samples

#[derive(Debug, Clone, Copy)]
struct GridSample {
    at: SampleRef,
    d: SurfaceDerivs,
}

/// The kept grid samples, the boundary edges and the evaluation magnitudes of one face.
struct Samples<'a> {
    body: &'a Body,
    grid: Vec<GridSample>,
    edges: Vec<EdgeIx>,
    /// `2^-40 (p_u + p_v + 2) (w_max / w_min) S` (module documentation).
    eval_guard: f64,
    /// `S`.
    scale: f64,
}

/// A sample's point, or why the whole recognition stops.
enum Stop {
    Fail(RecogError),
    Skip(Skip),
}

impl Samples<'_> {
    /// Calls `f` on every sample in order: grid row-major, then edges ascending, `k` ascending.
    fn each(&self, mut f: impl FnMut(SampleRef, V3) -> Result<(), Stop>) -> Result<(), Stop> {
        for g in &self.grid {
            f(g.at, g.d.p)?;
        }
        for &ei in &self.edges {
            let (curve, range) = edge_curve(self.body, ei).map_err(Stop::Fail)?;
            for k in 0..EDGE_SAMPLES {
                let t = edge_param(range, k);
                let p =
                    curve_point(curve, t).map_err(|error| Stop::Fail(RecogError::EdgeEval { edge: ei, k, error }))?;
                f(SampleRef::Edge { edge: ei, k }, p)?;
            }
        }
        Ok(())
    }

    fn count(&self) -> usize {
        self.grid.len() + self.edges.len() * EDGE_SAMPLES as usize
    }
}

fn edge_param(range: [f64; 2], k: u32) -> f64 {
    if k + 1 == EDGE_SAMPLES {
        range[1]
    } else {
        range[0] + ((range[1] - range[0]) * f64::from(k)) / f64::from(EDGE_SAMPLES - 1)
    }
}

fn grid_param(lo: f64, hi: f64, i: u32, n: u32) -> f64 {
    if i + 1 == n {
        hi
    } else {
        lo + ((hi - lo) * f64::from(i)) / f64::from(n - 1)
    }
}

fn edge_curve(body: &Body, ei: EdgeIx) -> Result<(&CurveDef, [f64; 2]), RecogError> {
    let e = body.edge(ei).ok_or(RecogError::UnknownEntity { kind: EntityKind::Edge, index: ei.index() })?;
    let c = e.curve().ok_or(RecogError::EdgeWithoutCurve { edge: ei })?;
    Ok((c, e.param_range()))
}

fn curve_point(c: &CurveDef, t: f64) -> Result<V3, EvalError> {
    match (c.as_nurbs(), c.as_analytic()) {
        (Some(n), _) => Ok(n.eval(t, 0)?.p),
        (None, Some(a)) => Ok(a.eval(t, 0)?.p),
        (None, None) => Err(EvalError::Inconsistent),
    }
}

/// `(w_max / w_min, max |P|inf)` of a NURBS curve's or surface's control data.
fn nurbs_magnitudes(ctrl: &[V3], weights: Option<&[f64]>) -> (f64, f64) {
    let mut pmax = 0.0;
    for c in ctrl {
        pmax = larger(pmax, inf_norm(*c));
    }
    let ratio = match weights {
        None => 1.0,
        Some(w) => {
            let (mut lo, mut hi) = (f64::INFINITY, 0.0);
            for &x in w {
                if x < lo {
                    lo = x;
                }
                if x > hi {
                    hi = x;
                }
            }
            hi / lo
        }
    };
    (ratio, pmax)
}

/// Magnitude of an analytic edge's evaluation (`|O|inf` plus its sizes and `|t|`).
fn analytic_magnitude(c: &AnalyticCurve, range: [f64; 2]) -> f64 {
    let t = larger(range[0].abs(), range[1].abs());
    match c {
        AnalyticCurve::Line(l) => inf_norm(l.placement().origin()) + t,
        AnalyticCurve::Circle(ci) => inf_norm(ci.placement().origin()) + 2.0 * ci.radius(),
        AnalyticCurve::Ellipse(el) => {
            let (a, b) = el.semi_axes();
            inf_norm(el.placement().origin()) + 2.0 * larger(a, b)
        }
    }
}

fn collect_samples<'a>(
    body: &'a Body,
    pcurves: &Pcurves,
    face: FaceIx,
    f: &Face,
    s: &NurbsSurface,
    n: u32,
) -> Result<(Samples<'a>, usize), RecogError> {
    let trim = TrimIndex::build(body, pcurves, face).map_err(RecogError::Trim)?;
    let ((u0, u1), (v0, v1)) = s.domain();
    let mut grid = Vec::with_capacity((n as usize) * (n as usize));
    let mut outside = 0usize;
    let mut scale = 0.0;
    for i in 0..n {
        let u = grid_param(u0, u1, i, n);
        for j in 0..n {
            let v = grid_param(v0, v1, j, n);
            if classify_uv(&trim, u, v, SAMPLE_BAND_M).map_err(RecogError::Trim)? == TrimClass::Outside {
                outside += 1;
                continue;
            }
            let d = s.eval(u, v, 2).map_err(|error| RecogError::SurfaceEval { i, j, error })?;
            scale = larger(scale, inf_norm(d.p));
            grid.push(GridSample { at: SampleRef::Grid { i, j }, d });
        }
    }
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
    let (ratio, pmax) = nurbs_magnitudes(s.ctrl(), s.weights());
    let mut degree = (s.degree_u() + s.degree_v() + 2) as f64;
    let mut ratio_all = ratio;
    scale = larger(scale, pmax);
    for &ei in &edges {
        let (c, range) = edge_curve(body, ei)?;
        // Every sample is evaluated once here, so an edge that cannot be sampled is refused
        // before any candidate is tried.
        for k in 0..EDGE_SAMPLES {
            let p =
                curve_point(c, edge_param(range, k)).map_err(|error| RecogError::EdgeEval { edge: ei, k, error })?;
            scale = larger(scale, inf_norm(p));
        }
        match (c.as_nurbs(), c.as_analytic()) {
            (Some(nc), _) => {
                let (r, pm) = nurbs_magnitudes(nc.ctrl(), nc.weights());
                ratio_all = larger(ratio_all, r);
                scale = larger(scale, pm);
                degree = larger(degree, (nc.degree() + 2) as f64);
            }
            (None, Some(a)) => scale = larger(scale, analytic_magnitude(a, range)),
            (None, None) => {}
        }
    }
    let eval_guard = ((EVAL_GUARD * degree) * ratio_all) * scale;
    if !(eval_guard.is_finite() && scale.is_finite()) {
        return Err(RecogError::NonFinite);
    }
    Ok((Samples { body, grid, edges, eval_guard, scale }, outside))
}

/// The kept grid sample nearest the centre of the normalised parameter square, and how many
/// were equally near.
fn centre_sample(grid: &[GridSample], n: u32) -> Option<(usize, usize)> {
    let c = i64::from(n) - 1;
    let mut best: Option<(i64, usize, usize)> = None;
    for (ix, g) in grid.iter().enumerate() {
        let SampleRef::Grid { i, j } = g.at else { continue };
        let di = 2 * i64::from(i) - c;
        let dj = 2 * i64::from(j) - c;
        let d = di * di + dj * dj;
        best = match best {
            None => Some((d, ix, 1)),
            Some((bd, bix, cnt)) => {
                if d < bd {
                    Some((d, ix, 1))
                } else if d == bd {
                    Some((bd, bix, cnt + 1))
                } else {
                    Some((bd, bix, cnt))
                }
            }
        };
    }
    best.map(|(_, ix, cnt)| (ix, cnt))
}

fn curvature_of(d: &SurfaceDerivs) -> Option<Curvature> {
    match (d.su, d.sv, d.suu, d.suv, d.svv) {
        (Some(su), Some(sv), Some(suu), Some(suv), Some(svv)) => {
            surface_curvature(su, sv, suu, suv, svv).ok().flatten()
        }
        _ => None,
    }
}

/// `(small |k|, its direction, large |k|, its direction, tie)`.
struct Principal {
    k_small: f64,
    d_small: V3,
    k_big: f64,
    d_big: V3,
    tie: bool,
}

fn principal(c: &Curvature) -> Result<Principal, Skip> {
    let (Some(d1), Some(d2)) = (c.d1, c.d2) else { return Err(Skip::Umbilic) };
    let (a1, a2) = (c.k1.abs(), c.k2.abs());
    if a1 <= a2 {
        Ok(Principal { k_small: c.k1, d_small: d1, k_big: c.k2, d_big: d2, tie: a1 == a2 })
    } else {
        Ok(Principal { k_small: c.k2, d_small: d2, k_big: c.k1, d_big: d1, tie: false })
    }
}

// ---------------------------------------------------------------- candidates

/// A built candidate: the analytic surface and the nominal parameters.
struct Built {
    surface: AnalyticSurface,
    params: NominalParams,
    /// `|origin|inf` plus the sizes.
    magnitude: f64,
}

struct Centre {
    p: V3,
    su: V3,
    curv: Curvature,
}

fn plane(c: &Centre) -> Result<Built, Skip> {
    let n = c.curv.normal;
    let (fr, pl) = frame(c.p, n, c.su)?;
    Ok(Built {
        surface: AnalyticSurface::Plane(Plane::new(pl)),
        params: NominalParams::Plane { frame: fr },
        magnitude: inf_norm(c.p),
    })
}

fn sphere(c: &Centre) -> Result<Built, Skip> {
    let n = c.curv.normal;
    let h = c.curv.mean;
    let o = centre_of(c.p, n, h)?;
    let r = radius_of(h)?;
    // Axis perpendicular to n, so p lies on the candidate's equator, not at a pole.
    let axis = orthogonal(n, c.su)?;
    let (fr, pl) = frame(o, axis, n)?;
    let s = Sphere::new(pl, r).map_err(Skip::Shape)?;
    Ok(Built {
        surface: AnalyticSurface::Sphere(s),
        params: NominalParams::Sphere { frame: fr, radius: r },
        magnitude: inf_norm(o) + r,
    })
}

fn cylinder(c: &Centre, pr: &Principal) -> Result<Built, Skip> {
    let n = c.curv.normal;
    let o = centre_of(c.p, n, pr.k_big)?;
    let r = radius_of(pr.k_big)?;
    let axis = unit(pr.d_small)?;
    let (fr, pl) = frame(o, axis, sub(c.p, o))?;
    let s = Cylinder::new(pl, r).map_err(Skip::Shape)?;
    Ok(Built {
        surface: AnalyticSurface::Cylinder(s),
        params: NominalParams::Cylinder { frame: fr, radius: r },
        magnitude: inf_norm(o) + r,
    })
}

/// The second sample of a cone or torus.
struct Second {
    /// Index into the kept grid samples.
    ix: usize,
    /// Its direction chosen by `dir_of` (circumferential).
    dir: V3,
    /// Its ruling (the principal direction of smaller `|k|`).
    ruling: V3,
    /// How many samples gave the same largest angle.
    count: usize,
}

/// The kept grid sample (other than the centre) whose direction `dir_of` makes the largest
/// angle with `c0`, by `|c0 x c|` (total order; the first of equal maxima).
fn second_sample(
    grid: &[GridSample],
    centre: usize,
    c0: V3,
    dir_of: impl Fn(&Principal) -> V3,
) -> Result<Option<Second>, Skip> {
    let mut best: Option<(f64, Second)> = None;
    for (ix, g) in grid.iter().enumerate() {
        if ix == centre {
            continue;
        }
        let Some(curv) = curvature_of(&g.d) else { continue };
        let Ok(pr) = principal(&curv) else { continue };
        let dir = dir_of(&pr);
        let s = norm(cross(c0, dir))?;
        if s == 0.0 {
            continue;
        }
        match &mut best {
            None => best = Some((s, Second { ix, dir, ruling: pr.d_small, count: 1 })),
            Some((bs, b)) => {
                if s > *bs {
                    *bs = s;
                    *b = Second { ix, dir, ruling: pr.d_small, count: 1 };
                } else if s == *bs {
                    b.count += 1;
                }
            }
        }
    }
    Ok(best.map(|(_, b)| b))
}

/// Midpoint of the closest points of the lines `p1 + s r1` and `p2 + t r2` (unit `r1`, `r2`).
fn closest_midpoint(p1: V3, r1: V3, p2: V3, r2: V3) -> Result<V3, Skip> {
    let w = sub(p1, p2);
    let b = dot(r1, r2);
    let d = dot(r1, w);
    let e = dot(r2, w);
    let x = cross(r1, r2);
    let den = dot(x, x);
    if den == 0.0 {
        return Err(Skip::ParallelRulings);
    }
    let s = (b * e - d) / den;
    let t = (e - b * d) / den;
    let a = add_scaled(p1, s, r1);
    let c = add_scaled(p2, t, r2);
    let m = [0.5 * (a[0] + c[0]), 0.5 * (a[1] + c[1]), 0.5 * (a[2] + c[2])];
    if finite3(m) {
        Ok(m)
    } else {
        Err(Skip::NonFinite)
    }
}

fn cone(c: &Centre, pr: &Principal, grid: &[GridSample], centre: usize) -> Result<(Built, SampleRef, usize), Skip> {
    let c0 = pr.d_big;
    let Some(Second { ix, dir: c1, ruling: r1, count }) = second_sample(grid, centre, c0, |q| q.d_big)? else {
        return Err(Skip::NoSecondSample);
    };
    let g = grid.get(ix).ok_or(Skip::NoSecondSample)?;
    let mut axis = unit(cross(c0, c1))?;
    let r0 = unit(pr.d_small)?;
    let apex = closest_midpoint(c.p, r0, g.d.p, unit(r1)?)?;
    if dot(sub(c.p, apex), axis) < 0.0 {
        axis = [0.0 - axis[0], 0.0 - axis[1], 0.0 - axis[2]];
    }
    let sin_a = norm(cross(r0, axis))?;
    let cos_a = dot(r0, axis).abs();
    let half = fid_num::f::atan2(sin_a, cos_a).map_err(|_| Skip::NonFinite)?;
    let (fr, pl) = frame(apex, axis, sub(c.p, apex))?;
    let s = Cone::new(pl, 0.0, half).map_err(Skip::Shape)?;
    let built = Built {
        surface: AnalyticSurface::Cone(s),
        params: NominalParams::Cone { frame: fr, radius: 0.0, half_angle: half },
        magnitude: inf_norm(apex),
    };
    Ok((built, g.at, count))
}

/// The second sample of a torus: the tube taken as the principal curvature nearer to `k_tube`.
struct TorusSecond {
    ix: usize,
    /// Its circumferential direction.
    circ: V3,
    /// Its tube curvature.
    k_tube: f64,
    count: usize,
}

fn torus_second(grid: &[GridSample], centre: usize, c0: V3, k_tube: f64) -> Result<Option<TorusSecond>, Skip> {
    let mut best: Option<(f64, TorusSecond)> = None;
    for (ix, g) in grid.iter().enumerate() {
        if ix == centre {
            continue;
        }
        let Some(curv) = curvature_of(&g.d) else { continue };
        let (Some(d1), Some(d2)) = (curv.d1, curv.d2) else { continue };
        let (e1, e2) = ((curv.k1 - k_tube).abs(), (curv.k2 - k_tube).abs());
        let (k, circ) = if e1 < e2 {
            (curv.k1, d2)
        } else if e2 < e1 {
            (curv.k2, d1)
        } else {
            continue;
        };
        let s = norm(cross(c0, circ))?;
        if s == 0.0 {
            continue;
        }
        match &mut best {
            None => best = Some((s, TorusSecond { ix, circ, k_tube: k, count: 1 })),
            Some((bs, b)) => {
                if s > *bs {
                    *bs = s;
                    *b = TorusSecond { ix, circ, k_tube: k, count: 1 };
                } else if s == *bs {
                    b.count += 1;
                }
            }
        }
    }
    Ok(best.map(|(_, b)| b))
}

fn torus(
    c: &Centre,
    pr: &Principal,
    grid: &[GridSample],
    centre: usize,
    tube: TubeChoice,
) -> Result<(Built, SampleRef, usize), Skip> {
    let (k_t, c0) = match tube {
        TubeChoice::Larger => (pr.k_big, pr.d_small),
        TubeChoice::Smaller => (pr.k_small, pr.d_big),
    };
    if k_t == 0.0 {
        return Err(Skip::ZeroCurvature);
    }
    let Some(TorusSecond { ix, circ: c1, k_tube: k_t1, count }) = torus_second(grid, centre, c0, k_t)? else {
        return Err(Skip::NoSecondSample);
    };
    let g = grid.get(ix).ok_or(Skip::NoSecondSample)?;
    let n1 = curvature_of(&g.d).ok_or(Skip::NoSecondSample)?.normal;
    let axis = unit(cross(c0, c1))?;
    let minor = radius_of(k_t)?;
    let m0 = centre_of(c.p, c.curv.normal, k_t)?;
    let m1 = centre_of(g.d.p, n1, k_t1)?;
    let o = closest_midpoint(m0, unit(cross(axis, c0))?, m1, unit(cross(axis, c1))?)?;
    let radial = sub(m0, o);
    let radial = add_scaled(radial, 0.0 - dot(radial, axis), axis);
    let major = norm(radial)?;
    let (fr, pl) = frame(o, axis, radial)?;
    let s = Torus::new(pl, major, minor).map_err(Skip::Shape)?;
    let built = Built {
        surface: AnalyticSurface::Torus(s),
        params: NominalParams::Torus { frame: fr, major_radius: major, minor_radius: minor },
        magnitude: inf_norm(o) + major + minor,
    };
    Ok((built, g.at, count))
}

// ---------------------------------------------------------------- verification

struct Worst {
    max: f64,
    at: SampleRef,
    count: usize,
}

fn track(worst: &mut Option<Worst>, d: f64, at: SampleRef) {
    match worst {
        None => *worst = Some(Worst { max: d, at, count: 1 }),
        Some(w) => {
            if d > w.max {
                *w = Worst { max: d, at, count: 1 };
            } else if d == w.max {
                w.count += 1;
            }
        }
    }
}

/// Verifies `surface` against every sample: `Ok(Ok(trial))`, `Ok(Err(skip))` for a sample
/// that cannot be inverted, `Err` for a sample that cannot be evaluated.
fn verify_surface(
    samples: &Samples<'_>,
    built: &Built,
    tol_m: f64,
    kind: NominalKind,
    ties: &mut Vec<TieNote>,
) -> Result<Result<Trial, Skip>, RecogError> {
    let mut worst: Option<Worst> = None;
    let r = samples.each(|at, q| {
        let foot = built.surface.invert(q).map_err(|error| Stop::Skip(Skip::Inversion { sample: at, error }))?;
        track(&mut worst, foot.distance, at);
        Ok(())
    });
    match r {
        Ok(()) => {}
        Err(Stop::Fail(e)) => return Err(e),
        Err(Stop::Skip(s)) => return Ok(Err(s)),
    }
    let guard = samples.eval_guard + INVERT_GUARD * (samples.scale + built.magnitude);
    finish(worst, guard, tol_m, kind, ties)
}

fn finish(
    worst: Option<Worst>,
    guard: f64,
    tol_m: f64,
    kind: NominalKind,
    ties: &mut Vec<TieNote>,
) -> Result<Result<Trial, Skip>, RecogError> {
    let Some(w) = worst else { return Err(RecogError::NoSamples) };
    if !guard.is_finite() {
        return Err(RecogError::NonFinite);
    }
    if w.count > 1 {
        ties.push(TieNote::WorstSample { kind, count: w.count });
    }
    let total = w.max + guard;
    Ok(Ok(Trial::Verified { max_deviation_m: w.max, worst: w.at, guard_m: guard, within_tol: total <= tol_m }))
}

/// The material side for an accepted face candidate, or `None` when undecided.
fn material(built: &Built, c: &Centre, sense: Sense) -> Option<Material> {
    let foot = built.surface.invert(c.p).ok()?;
    let normal = built.surface.normal(foot.u, foot.v).ok()??;
    let d = dot(normal, c.curv.normal);
    let aligned = if d > 0.0 {
        true
    } else if d < 0.0 {
        false
    } else {
        return None;
    };
    Some(if aligned == (sense == Sense::Same) { Material::Outside } else { Material::Inside })
}

/// The smallest verified deviation among the trials (earliest on equality).
fn best_of(trials: &[CandidateTrial], ties: &mut Vec<TieNote>) -> (Option<NominalKind>, Option<f64>) {
    let mut best: Option<(NominalKind, f64, usize)> = None;
    for t in trials {
        let d = match t.trial {
            Trial::Verified { max_deviation_m, .. } => max_deviation_m,
            Trial::Skipped(Skip::MaterialUndecided { max_deviation_m }) => max_deviation_m,
            _ => continue,
        };
        best = match best {
            None => Some((t.kind, d, 1)),
            Some((k, bd, cnt)) => {
                if d < bd {
                    Some((t.kind, d, 1))
                } else if d == bd {
                    Some((k, bd, cnt + 1))
                } else {
                    Some((k, bd, cnt))
                }
            }
        };
    }
    match best {
        None => (None, None),
        Some((k, d, cnt)) => {
            if cnt > 1 {
                ties.push(TieNote::BestDeviation { count: cnt });
            }
            (Some(k), Some(d))
        }
    }
}

// ---------------------------------------------------------------- the candidate loop

/// One candidate position in the fixed order.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Slot {
    kind: NominalKind,
    tube: Option<TubeChoice>,
}

/// What one candidate attempt gave the loop.
enum Attempt {
    /// Skipped, or verified but not within the tolerance.
    Tried(Trial),
    /// Verified within the tolerance: the element, or `None` when its material side is
    /// undecided. Either way the search ends here (REQ-004: the first that passes).
    Passed { trial: Trial, element: Option<NominalElement> },
}

/// Runs the candidates in `slots` order until one is within the tolerance; every later one is
/// `NotTried`. A passing candidate whose material side is undecided ends the search too, as
/// `Skipped(MaterialUndecided)` with no element.
fn run_slots(
    slots: &[Slot],
    mut attempt: impl FnMut(Slot) -> Result<(Attempt, Option<SampleRef>), RecogError>,
) -> Result<(Vec<CandidateTrial>, Option<NominalElement>), RecogError> {
    let mut out = Vec::with_capacity(slots.len());
    let mut accepted = None;
    let mut done = false;
    for &slot in slots {
        if done {
            out.push(CandidateTrial { kind: slot.kind, trial: Trial::NotTried, second: None, tube: slot.tube });
            continue;
        }
        let (a, second) = attempt(slot)?;
        let trial = match a {
            Attempt::Tried(t) => t,
            Attempt::Passed { trial, element: Some(e) } => {
                accepted = Some(e);
                done = true;
                trial
            }
            Attempt::Passed { trial, element: None } => {
                done = true;
                match trial {
                    Trial::Verified { max_deviation_m, .. } => {
                        Trial::Skipped(Skip::MaterialUndecided { max_deviation_m })
                    }
                    t => t,
                }
            }
        };
        out.push(CandidateTrial { kind: slot.kind, trial, second, tube: slot.tube });
    }
    Ok((out, accepted))
}

// ---------------------------------------------------------------- faces

const FACE_ORDER: [Slot; 6] = [
    Slot { kind: NominalKind::Plane, tube: None },
    Slot { kind: NominalKind::Sphere, tube: None },
    Slot { kind: NominalKind::Cylinder, tube: None },
    Slot { kind: NominalKind::Cone, tube: None },
    Slot { kind: NominalKind::Torus, tube: Some(TubeChoice::Larger) },
    Slot { kind: NominalKind::Torus, tube: Some(TubeChoice::Smaller) },
];

fn nurbs_face(
    body: &Body,
    pcurves: &Pcurves,
    face: FaceIx,
    f: &Face,
    s: &NurbsSurface,
    params: RecogParams,
) -> Result<Recognition, RecogError> {
    let n = params.grid;
    let (samples, outside) = collect_samples(body, pcurves, face, f, s, n)?;
    if samples.count() == 0 {
        return Err(RecogError::NoSamples);
    }
    let mut report = RecogReport {
        tol_m: params.tol_m,
        grid: Some(n),
        grid_samples: samples.grid.len(),
        grid_outside: outside,
        edge_samples: samples.edges.len() * EDGE_SAMPLES as usize,
        centre: None,
        candidates: Vec::with_capacity(FACE_ORDER.len()),
        ties: Vec::new(),
    };
    let mut chosen: Option<(usize, &GridSample)> = None;
    if let Some((ix, count)) = centre_sample(&samples.grid, n) {
        if count > 1 {
            report.ties.push(TieNote::CentreSample { count });
        }
        chosen = samples.grid.get(ix).map(|g| (ix, g));
    }
    report.centre = chosen.map(|(_, g)| g.at);
    // The centre's data, or `None` when it has no normal or curvature (every candidate is then
    // skipped as `CentreDegenerate`).
    let centre = chosen.and_then(|(ix, g)| {
        let curv = curvature_of(&g.d)?;
        Some((ix, Centre { p: g.d.p, su: g.d.su?, curv }))
    });
    let principal_dirs = centre.as_ref().map(|c| principal(&c.1.curv));
    if let Some(Ok(pr)) = &principal_dirs {
        if pr.tie {
            report.ties.push(TieNote::PrincipalMagnitude);
        }
    }
    let ties = &mut report.ties;
    let (candidates, accepted) = run_slots(&FACE_ORDER, |slot| {
        let kind = slot.kind;
        let Some((cix, c)) = &centre else { return Ok((Attempt::Tried(Trial::Skipped(Skip::CentreDegenerate)), None)) };
        let built: Result<(Built, Option<SampleRef>), Skip> = match (kind, &principal_dirs) {
            (NominalKind::Plane, _) => plane(c).map(|b| (b, None)),
            (NominalKind::Sphere, _) => sphere(c).map(|b| (b, None)),
            (_, Some(Err(e))) => Err(*e),
            (NominalKind::Cylinder, Some(Ok(pr))) => cylinder(c, pr).map(|b| (b, None)),
            (NominalKind::Cone, Some(Ok(pr))) => cone(c, pr, &samples.grid, *cix).map(|(b, at, cnt)| {
                if cnt > 1 {
                    ties.push(TieNote::SecondSample { kind, count: cnt });
                }
                (b, Some(at))
            }),
            (NominalKind::Torus, Some(Ok(pr))) => match slot.tube {
                Some(tube) => torus(c, pr, &samples.grid, *cix, tube).map(|(b, at, cnt)| {
                    if cnt > 1 {
                        ties.push(TieNote::SecondSample { kind, count: cnt });
                    }
                    (b, Some(at))
                }),
                None => Err(Skip::CentreDegenerate),
            },
            _ => Err(Skip::CentreDegenerate),
        };
        let (b, second) = match built {
            Ok(x) => x,
            Err(skip) => return Ok((Attempt::Tried(Trial::Skipped(skip)), None)),
        };
        let trial = match verify_surface(&samples, &b, params.tol_m, kind, ties)? {
            Err(skip) => Trial::Skipped(skip),
            Ok(t) => t,
        };
        let attempt = match trial {
            Trial::Verified { max_deviation_m, within_tol: true, .. } => {
                let element = material(&b, c, f.sense())
                    .map(|m| NominalElement::recognised(b.params, Some(m), f.id().clone(), max_deviation_m));
                Attempt::Passed { trial, element }
            }
            t => Attempt::Tried(t),
        };
        Ok((attempt, second))
    })?;
    report.candidates = candidates;
    Ok(match accepted {
        Some(element) => Recognition::Recognised { element, report },
        None => {
            let (best_kind, best_deviation_m) = best_of(&report.candidates, &mut report.ties);
            Recognition::NotRecognised { entity: f.id().clone(), best_kind, best_deviation_m, report }
        }
    })
}

// ---------------------------------------------------------------- edges

struct BuiltCurve {
    curve: AnalyticCurve,
    params: NominalParams,
    magnitude: f64,
}

fn line_candidate(p: V3, d1: V3) -> Result<BuiltCurve, Skip> {
    let t = unit(d1)?;
    // Any unit axis perpendicular to the line: the coordinate axis least aligned with it.
    let a = [t[0].abs(), t[1].abs(), t[2].abs()];
    let e = if a[0] <= a[1] && a[0] <= a[2] {
        [1.0, 0.0, 0.0]
    } else if a[1] <= a[2] {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let axis = orthogonal(t, e)?;
    if !finite3(p) {
        return Err(Skip::NonFinite);
    }
    let pl = Placement::new(p, axis, t).map_err(Skip::Shape)?;
    Ok(BuiltCurve {
        curve: AnalyticCurve::Line(Line::new(pl)),
        params: NominalParams::Line { frame: Frame { origin: p, axis, ref_dir: t } },
        magnitude: inf_norm(p),
    })
}

fn circle_candidate(p: V3, d1: V3, d2: V3) -> Result<BuiltCurve, Skip> {
    let g = curve_geometry(d1, d2).map_err(|_| Skip::NonFinite)?;
    let (Some(t), Some(kappa)) = (g.tangent, g.curvature) else { return Err(Skip::CentreDegenerate) };
    if kappa == 0.0 {
        return Err(Skip::ZeroCurvature);
    }
    let nvec = unit(add_scaled(d2, 0.0 - dot(d2, t), t))?;
    let o = centre_of(p, nvec, kappa)?;
    let r = radius_of(kappa)?;
    let axis = unit(cross(t, nvec))?;
    let (fr, pl) = frame(o, axis, sub(p, o))?;
    let c = Circle::new(pl, r).map_err(Skip::Shape)?;
    Ok(BuiltCurve {
        curve: AnalyticCurve::Circle(c),
        params: NominalParams::Circle { frame: fr, radius: r },
        magnitude: inf_norm(o) + r,
    })
}

fn nurbs_edge(
    edge: EdgeIx,
    id: &TopologyId,
    c: &NurbsCurve,
    range: [f64; 2],
    tol_m: f64,
) -> Result<Recognition, RecogError> {
    let mut pts: Vec<(SampleRef, V3)> = Vec::with_capacity(EDGE_SAMPLES as usize);
    let mut mid: Option<CurveDerivs> = None;
    let mut scale = 0.0;
    for k in 0..EDGE_SAMPLES {
        let order = if k == EDGE_SAMPLES / 2 { 2 } else { 0 };
        let d = c.eval(edge_param(range, k), order).map_err(|error| RecogError::EdgeEval { edge, k, error })?;
        scale = larger(scale, inf_norm(d.p));
        if order == 2 {
            mid = Some(d);
        }
        pts.push((SampleRef::Edge { edge, k }, d.p));
    }
    let (ratio, pmax) = nurbs_magnitudes(c.ctrl(), c.weights());
    scale = larger(scale, pmax);
    let eval_guard = ((EVAL_GUARD * (c.degree() + 2) as f64) * ratio) * scale;
    if !eval_guard.is_finite() {
        return Err(RecogError::NonFinite);
    }
    let mut report = RecogReport {
        tol_m,
        grid: None,
        grid_samples: 0,
        grid_outside: 0,
        edge_samples: pts.len(),
        centre: Some(SampleRef::Edge { edge, k: EDGE_SAMPLES / 2 }),
        candidates: Vec::with_capacity(2),
        ties: Vec::new(),
    };
    let ties = &mut report.ties;
    let slots = [Slot { kind: NominalKind::Line, tube: None }, Slot { kind: NominalKind::Circle, tube: None }];
    let (candidates, accepted) = run_slots(&slots, |slot| {
        let kind = slot.kind;
        let built = match (mid.as_ref(), kind) {
            (Some(CurveDerivs { p, d1: Some(d1), .. }), NominalKind::Line) => line_candidate(*p, *d1),
            (Some(CurveDerivs { p, d1: Some(d1), d2: Some(d2), .. }), _) => circle_candidate(*p, *d1, *d2),
            _ => Err(Skip::CentreDegenerate),
        };
        let b = match built {
            Ok(b) => b,
            Err(skip) => return Ok((Attempt::Tried(Trial::Skipped(skip)), None)),
        };
        let mut worst: Option<Worst> = None;
        for &(at, q) in &pts {
            match b.curve.invert(q) {
                Ok(foot) => track(&mut worst, foot.distance, at),
                Err(error) => return Ok((Attempt::Tried(Trial::Skipped(Skip::Inversion { sample: at, error })), None)),
            }
        }
        let guard = eval_guard + INVERT_GUARD * (scale + b.magnitude);
        let trial = match finish(worst, guard, tol_m, kind, ties)? {
            Ok(t) => t,
            Err(s) => Trial::Skipped(s),
        };
        let attempt = match trial {
            Trial::Verified { max_deviation_m, within_tol: true, .. } => Attempt::Passed {
                trial,
                element: Some(NominalElement::recognised(b.params, None, id.clone(), max_deviation_m)),
            },
            t => Attempt::Tried(t),
        };
        Ok((attempt, None))
    })?;
    report.candidates = candidates;
    Ok(match accepted {
        Some(element) => Recognition::Recognised { element, report },
        None => {
            let (best_kind, best_deviation_m) = best_of(&report.candidates, &mut report.ties);
            Recognition::NotRecognised { entity: id.clone(), best_kind, best_deviation_m, report }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topo::Label;

    fn verified(within_tol: bool) -> Trial {
        Trial::Verified { max_deviation_m: 0.25, worst: SampleRef::Grid { i: 0, j: 0 }, guard_m: 0.0, within_tol }
    }

    /// REQ-004: a candidate within the tolerance whose material side is undecided ends the
    /// search with no element; no later kind is tried.
    #[test]
    fn material_undecided_stops_the_search() {
        let mut calls = 0usize;
        let r = run_slots(&FACE_ORDER, |slot| {
            calls += 1;
            Ok(match slot.kind {
                NominalKind::Plane | NominalKind::Sphere => (Attempt::Tried(verified(false)), None),
                _ => (Attempt::Passed { trial: verified(true), element: None }, None),
            })
        });
        let (trials, accepted) = match r {
            Ok(v) => v,
            Err(e) => {
                assert_eq!(e.code(), "", "{e}");
                return;
            }
        };
        assert_eq!(calls, 3);
        assert!(accepted.is_none());
        assert_eq!(trials.len(), FACE_ORDER.len());
        assert_eq!(trials[2].kind, NominalKind::Cylinder);
        assert_eq!(trials[2].trial, Trial::Skipped(Skip::MaterialUndecided { max_deviation_m: 0.25 }));
        for t in &trials[3..] {
            assert_eq!(t.trial, Trial::NotTried);
        }
        assert_eq!(trials[4].tube, Some(TubeChoice::Larger));
        assert_eq!(trials[5].tube, Some(TubeChoice::Smaller));
        let mut ties = Vec::new();
        assert_eq!(best_of(&trials, &mut ties), (Some(NominalKind::Plane), Some(0.25)));
        assert_eq!(ties, [TieNote::BestDeviation { count: 3 }]);
    }

    /// The first candidate with an element is accepted and ends the search.
    #[test]
    fn first_passing_candidate_is_accepted() {
        let label = Label::new("f.test");
        assert!(label.is_some());
        let Some(label) = label else { return };
        let e = NominalElement::recognised(
            NominalParams::Point { point: [0.0; 3] },
            None,
            TopologyId::Imported(label),
            0.25,
        );
        let mut calls = 0usize;
        let r = run_slots(&FACE_ORDER, |_| {
            calls += 1;
            Ok((Attempt::Passed { trial: verified(true), element: Some(e.clone()) }, None))
        });
        let (trials, accepted) = match r {
            Ok(v) => v,
            Err(e) => {
                assert_eq!(e.code(), "", "{e}");
                return;
            }
        };
        assert_eq!(calls, 1);
        assert_eq!(accepted, Some(e));
        assert_eq!(trials[0].trial, verified(true));
        assert!(trials[1..].iter().all(|t| t.trial == Trial::NotTried));
    }
}
