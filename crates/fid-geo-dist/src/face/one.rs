//! Closest point on a single trimmed CAD face. Spec node `GEO.DIST.FACE.ONE`.
//!
//! [`FaceProjector::new`] prepares one face of a [`Body`] (its [`TrimIndex`], its boundary
//! edges and vertices, and for a NURBS face its Bézier patches); [`FaceProjector::project`]
//! returns the closest point of the trimmed face to a query, or [`FaceProjection::NoHit`]
//! beyond a maximum distance. [`project_face`] does both for one query. Only the exact surface,
//! the exact edge curves (or pcurves on the exact surface) and the trimming data are read,
//! never a tessellation (REQ-005).
//!
//! # Candidates (REQ-001), visited in this fixed order (REQ-006)
//!
//! 1. **Boundary edges** in ascending edge ID. An edge used twice by the face (a seam) and an
//!    edge whose image is a single point (a pole: no 3-D curve, both ends the same vertex,
//!    and its pcurve's surface image within [`DEFAULT_TOL_M`] of that vertex at five
//!    parameters) are not boundary and are skipped. The closest point on the edge over its
//!    parameter range: a line by projection, a circle by GEO.NURBS.ANALYTIC inversion shifted
//!    into the range (the distance along a circle has one minimum, so outside the range the
//!    minimum is an end), an ellipse arc, a NURBS curve or an edge given only by its pcurve
//!    (`S o c`) by the Lipschitz branch and bound of `curve` (module docs there). A foot at an
//!    end of an open edge is left to the vertex candidate; a closed edge (start vertex = end
//!    vertex) has no corner, and its feet are always the edge's.
//! 2. **Boundary vertices**: the ends of open boundary edges, in ascending vertex ID.
//! 3. **NURBS seams and poles** (points of the face, reported as Interior): on a NURBS
//!    face, where the surface may be only C0 across a seam or singular at a pole (so the
//!    closest point need not be a stationary point of any patch), every seam edge is a curve
//!    candidate over its whole range (ascending edge ID), and every pole is a point
//!    candidate: the vertex of a pole edge, and the image of a degenerate boundary line of
//!    the parameter domain (all its control points equal within `2^-40` of the largest
//!    coordinate) that a trimming segment ends on. On analytic faces the closed forms below
//!    already cover seams and poles.
//! 4. **Interior stationary points** that could still win (lower distance, or a tie the
//!    interior wins), kept when the face contains them (REQ-002, see *Trim test*). Analytic
//!    surfaces in closed form, in the surface's placement with `rho = hypot(x, y)`,
//!    `phi = atan2(y, x)`: plane 1 (`(x, y)`); cylinder 2 (`phi`, `phi + pi` at `v = z`);
//!    sphere 2 (the point on the ray through the query and its antipode); cone 2 plus the apex
//!    (the foot on each of the two generator lines in the query's meridian plane, both
//!    nappes); torus 4 (near and far point of the tube circle on each side of the axis).
//!    Where the stationary points form a circle or a sphere (query on the axis, at a sphere
//!    centre or a tube centre), 16 points of it (and 7 latitudes on a sphere) are taken: the
//!    distance is the same on the whole set, and if none of the samples lies in the face the
//!    set meets the boundary, where an edge foot is at least as close. NURBS surfaces: the
//!    branch and bound of `patch` (module docs there), pruned by the best boundary distance
//!    and the maximum distance.
//!
//! # Trim test
//!
//! [`classify_uv`] at `topo_tol_m`: Inside keeps the candidate, Outside drops it. In the
//! boundary band the side is decided on the exact boundary instead, so a candidate just
//! outside the trim is not taken for the face (the band is `1e-8 m` by default, ten times the
//! comparison tolerance of REQ-002): the nearest boundary point `c` of the candidate foot is
//! found on the exact edges and corners. Without a boundary, or within `1e-12 m` of it, the
//! candidate is kept (the band rule). It is also kept when `c` is
//! farther than `2 max(topo_tol_m, DEFAULT_TOL_M)`: a trimming curve lies within
//! [`DEFAULT_TOL_M`] of its edge, so the band met no boundary edge but a seam that is no period
//! line of the surface (a slit) or a pole, and the face lies on both sides of those. Otherwise,
//! with `x` the candidate foot:
//!
//! - **`c` on an edge.** The face lies on one side of an edge all along it. Which side is
//!   found at the middle of the edge's range, away from its corners: the points `4, 16, 64
//!   tol_m` from it along `+-(N x T)` (`N` the surface normal, `T` the edge's tangent) are
//!   classified until one of the two is Inside and the other Outside or past the end of the
//!   surface (a spline patch may end at the edge; the surface's nearest point is then more than
//!   half as far from the probe as the edge is). The candidate is in the
//!   face when `(x - c) . (N x T)` at `c` has the inner side's sign. Where a normal, a tangent or
//!   the side cannot be had, the parameters `uv_c + s (uv - uv_c)` with `s |x - c| = 4, 16, 64
//!   tol_m` are classified instead and the first Inside or Outside answer decides.
//! - **`c` a corner.** Then neither edge has a point nearer to `x`, so the ray from `c`
//!   through `x` makes at least a right angle with both, and all of it near `c` lies on one
//!   side of the boundary. Its points at `4, 16, 64 tol_m` are put on the surface and
//!   classified with a quarter of that length as the band; the first Inside or Outside
//!   answer decides.
//!
//! When every answer is the band (the face or a gap in it is narrower than these points reach),
//! no side is guessed: the query fails with [`FaceError::Side`]. When the band search
//! exceeds its budget ([`TrimError::Budget`], next to a sphere pole, whose coedge is a single
//! point) and the candidate is farther than `2 tol_m` from every edge and corner, the
//! classification is repeated with half that distance as the band; only Outside drops it.
//!
//! **Cone nappes** (added by GEO.DIST.FACE.BODY): GEO.CAD.TOPO.TRIM does not treat a cone's
//! apex line `v = v_apex` (`r0 + v tan a = 0`) as boundary, so a candidate on the other nappe
//! of a face whose trim lies on one nappe could classify Inside. When every trimming segment
//! end lies on one side of `v_apex` (farther than [`DEFAULT_TOL_M`] along the generators), a
//! candidate on the other side is dropped before classification ([`cone_nappe`]), without any
//! tolerance: the normal of the other nappe points the opposite way, and on a flat cone a foot
//! `h` past the apex along the axis lies `h / tan(base angle)` from it. The apex is a candidate of
//! its own, so what rounding drops there costs no distance.
//!
//! # Choice
//!
//! The smallest distance; within [`FACE_TIE_WINDOW_M`] of each other, Interior before Edge
//! before Vertex, then the lower entity ID (edges and vertices are visited in ID order, so
//! the earlier candidate wins). The surface parameters of an edge or vertex foot are found
//! by inverting the foot onto the face surface (GEO.NURBS.ANALYTIC or GEO.NURBS.INVERT), or
//! from the pcurve for an edge given by its pcurve.
//!
//! # Determinism (D0, KNP-1)
//!
//! Binary64 `+ - * /` written one operation at a time (no FMA, no `f64::min`/`max`),
//! `sqrt`, `hypot`, `atan2`, `sin`, `cos`, `tan` only from `fid_num::f` (directly or inside
//! GEO.NURBS), vectors, sorted lists and binary heaps keyed by bit patterns and sequence
//! numbers, every loop bounded. Nothing panics.

mod bounds;
mod curve;
mod patch;

use core::f64::consts::{FRAC_PI_2, PI, TAU};
use core::fmt;

use fid_geo_cad::{
    classify_uv, derive_pcurves, Body, Curve2, EdgeIx, FaceIx, PcurveError, Pcurves, TopologyId, TrimClass, TrimError,
    TrimIndex, VertexIx, DEFAULT_TOL_M,
};
use fid_geo_nurbs::{
    invert_surface, AnalyticCurve, AnalyticSurface, Circle, Curve, InvertError, Line, NurbsSurface, Surface,
    SurfaceInverter,
};

use crate::FACE_TIE_WINDOW_M;

pub use patch::{BUDGET as PATCH_BUDGET, MAX_DEPTH as PATCH_MAX_DEPTH};

/// Inflation of every Lipschitz bound (`1 + 2^-20`).
const LIPSCHITZ_INFLATE: f64 = 1.0 + 1.0 / 1_048_576.0;
/// Relative on-axis test of the analytic closed forms (GEO.NURBS.ANALYTIC `AXIS_REL`).
const AXIS_REL: f64 = 1e-14;
/// An interior candidate in the trim band this close to the exact boundary is kept (metres).
const SIDE_FLOOR_M: f64 = 1e-12;
/// Distances from the boundary at which its sides are told apart, in topology tolerances.
const REACH: [f64; 3] = [4.0, 16.0, 64.0];
/// Samples of a circle of stationary points.
const RING: usize = 16;

// ---------------------------------------------------------------- public types

/// Query options (Design: `FaceQueryOptions { max_distance, topo_tol_m }`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceQueryOptions {
    /// REQ-004: no hit when the closest point is farther than this (metres).
    pub max_distance: Option<f64>,
    /// The boundary band of the trim classification (metres).
    pub topo_tol_m: f64,
}

impl Default for FaceQueryOptions {
    /// No maximum distance; the GEO.CAD.TOPO default tolerance (1e-8 m).
    fn default() -> Self {
        FaceQueryOptions { max_distance: None, topo_tol_m: DEFAULT_TOL_M }
    }
}

/// Where on the face the foot lies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FaceFeature {
    /// A stationary point of the distance inside the trimmed region (or within the topology
    /// tolerance of its boundary).
    Interior,
    /// A point of this boundary edge, not at a corner.
    Edge(TopologyId),
    /// This boundary vertex (a corner).
    Vertex(TopologyId),
}

/// The closest point of a trimmed face.
#[derive(Debug, Clone, PartialEq)]
pub struct FaceHit {
    /// The closest point, on the exact surface.
    pub foot: [f64; 3],
    /// `|p - foot|`, metres.
    pub distance: f64,
    /// The face's topology ID.
    pub face: TopologyId,
    /// Surface parameters of the foot.
    pub uv: [f64; 2],
    pub feature: FaceFeature,
}

/// Result of one query.
#[derive(Debug, Clone, PartialEq)]
pub enum FaceProjection {
    Hit(FaceHit),
    /// REQ-004: nothing within the maximum distance.
    NoHit,
}

/// Why a face cannot be projected onto.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsupported {
    /// A NURBS face surface with an interior knot of multiplicity at least the degree (a
    /// possible crease, where the closest point need not be a stationary point).
    Crease,
    /// The knot vector could not be decomposed into Bézier patches.
    KnotLayout,
    /// The face surface is neither analytic nor NURBS.
    Surface,
}

/// Errors of this leaf.
#[derive(Debug, Clone, PartialEq)]
pub enum FaceError {
    /// The query has a NaN or infinite coordinate.
    NonFiniteQuery,
    /// `topo_tol_m` is not finite and positive, or `max_distance` is NaN or negative.
    BadOptions,
    /// The face index is not in the body.
    UnknownFace,
    /// [`project_face`]: the pcurves could not be derived.
    Pcurve(PcurveError),
    /// The trim index could not be built or a classification failed.
    Trim(TrimError),
    /// A boundary edge has neither a 3-D curve nor a pcurve on this face.
    NoEdgeGeometry { edge: TopologyId },
    /// The face is outside what this leaf handles.
    Unsupported(Unsupported),
    /// The nearest point of the surface lies within the topology tolerance of the boundary, and
    /// the face or a gap in it is too narrow there to tell whether it is on the face.
    Side,
    /// An evaluation failed or overflowed.
    NonFinite,
    /// The NURBS search could not resolve every part of the face that might hold a closer
    /// point (a continuum of closest points, or the node budget); `best` is the best found.
    NonConvergence { best: Option<FaceHit> },
}

impl FaceError {
    /// Stable variant name.
    pub fn code(&self) -> &'static str {
        match self {
            FaceError::NonFiniteQuery => "NonFiniteQuery",
            FaceError::BadOptions => "BadOptions",
            FaceError::UnknownFace => "UnknownFace",
            FaceError::Pcurve(_) => "Pcurve",
            FaceError::Trim(_) => "Trim",
            FaceError::NoEdgeGeometry { .. } => "NoEdgeGeometry",
            FaceError::Unsupported(_) => "Unsupported",
            FaceError::Side => "Side",
            FaceError::NonFinite => "NonFinite",
            FaceError::NonConvergence { .. } => "NonConvergence",
        }
    }
}

impl fmt::Display for FaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FaceError::NonFiniteQuery => f.write_str("query point is not finite"),
            FaceError::Side => f.write_str("the face is too narrow at its boundary to tell which side a point is on"),
            FaceError::BadOptions => f.write_str("bad options: topology tolerance or maximum distance"),
            FaceError::UnknownFace => f.write_str("face is not in the body"),
            FaceError::Pcurve(e) => write!(f, "pcurves: {e}"),
            FaceError::Trim(e) => write!(f, "trim: {e}"),
            FaceError::NoEdgeGeometry { edge } => write!(f, "edge {edge} has no curve and no pcurve"),
            FaceError::Unsupported(u) => write!(f, "unsupported face: {u:?}"),
            FaceError::NonFinite => f.write_str("evaluation failed or overflowed"),
            FaceError::NonConvergence { .. } => f.write_str("the face search did not converge"),
        }
    }
}

impl core::error::Error for FaceError {}

impl From<TrimError> for FaceError {
    fn from(e: TrimError) -> Self {
        FaceError::Trim(e)
    }
}

impl From<Unsupported> for FaceError {
    fn from(e: Unsupported) -> Self {
        FaceError::Unsupported(e)
    }
}

// ---------------------------------------------------------------- small helpers

fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

fn hyp(a: f64, b: f64) -> Result<f64, FaceError> {
    fid_num::f::hypot(a, b).map_err(|_| FaceError::NonFinite)
}

/// `hypot(hypot(a0, a1), a2)`.
fn norm3(a: [f64; 3]) -> Result<f64, FaceError> {
    let d = hyp(hyp(a[0], a[1])?, a[2])?;
    if d.is_finite() {
        Ok(d)
    } else {
        Err(FaceError::NonFinite)
    }
}

/// `b` if `b > a`, else `a` (no `f64::max`).
fn fmax(a: f64, b: f64) -> f64 {
    if b > a {
        b
    } else {
        a
    }
}

/// A key whose unsigned order is the numeric order of finite `x`.
fn ord_key(x: f64) -> u64 {
    let b = x.to_bits();
    if b >> 63 == 1 {
        !b
    } else {
        b | (1 << 63)
    }
}

impl Searched {
    /// A candidate at distance `d` is known.
    fn know(&mut self, d: f64) {
        if d < self.least {
            self.least = d;
        }
    }
}

fn num(r: Result<f64, fid_num::NumError>) -> Result<f64, FaceError> {
    r.map_err(|_| FaceError::NonFinite)
}

/// `x` moved into `[0, 2 pi)` by at most one period.
fn wrap(x: f64) -> f64 {
    if x < 0.0 {
        x + TAU
    } else if x >= TAU {
        x - TAU
    } else {
        x
    }
}

// ---------------------------------------------------------------- prepared face

#[derive(Debug, Clone, Copy)]
enum SurfRef<'a> {
    Analytic(&'a AnalyticSurface),
    Nurbs(&'a NurbsSurface),
}

impl<'a> SurfRef<'a> {
    fn dyn_surface(&self) -> &'a dyn Surface {
        match *self {
            SurfRef::Analytic(s) => s,
            SurfRef::Nurbs(s) => s,
        }
    }
}

#[derive(Clone, Copy)]
enum Geom<'a> {
    Line(&'a Line),
    Circle(&'a Circle),
    /// `Sync`, so a prepared face can be shared by batch worker threads (GEO.DIST.FACE.BODY).
    Curve(&'a (dyn Curve + Sync)),
    OnSurface(&'a Curve2),
}

#[derive(Clone)]
struct BEdge<'a> {
    id: TopologyId,
    geom: Geom<'a>,
    range: [f64; 2],
    closed: bool,
    lip: f64,
    bounds: Option<bounds::EdgeBox>,
    places: curve::Places,
}

/// The closest point on an edge: foot and (for an edge given by its pcurve) the surface
/// parameters.
#[derive(Debug, Clone, Copy)]
struct EdgeFoot {
    foot: [f64; 3],
    /// Parameter on the edge (a circle's up to whole turns).
    t: f64,
    uv: Option<[f64; 2]>,
}

/// The edges that a query has searched so far.
struct Searched {
    /// Of every edge a lower bound of its distance, or `None` once it is searched.
    open: Vec<Option<f64>>,
    /// The foot and its distance of every edge that has one.
    feet: Vec<Option<(f64, EdgeFoot)>>,
    /// The least distance of a candidate that is known.
    least: f64,
}

/// What the search of one edge found.
enum Edge {
    Foot(EdgeFoot),
    /// The foot is an end of an open edge.
    End,
    /// Every point is farther than the limit, and at least this far.
    Beyond(f64),
}

/// The nearest point of the boundary: on an edge, or a corner.
enum Near<'s, 'a> {
    Edge(&'s BEdge<'a>, EdgeFoot),
    Corner([f64; 3]),
}

/// One face of a body, prepared for repeated queries.
pub struct FaceProjector<'a> {
    face_id: TopologyId,
    trim: TrimIndex,
    surf: SurfRef<'a>,
    inverter: Option<SurfaceInverter<'a>>,
    patches: Option<patch::Patches>,
    edges: Vec<BEdge<'a>>,
    vertices: Vec<(TopologyId, [f64; 3])>,
    /// NURBS face: seam edges (points of the face, not boundary), ascending edge ID.
    seams: Vec<BEdge<'a>>,
    /// NURBS face: pole points of the face with their parameters.
    poles: Vec<Pole>,
    /// Cone face: `(v_apex, side)` when its trim lies on one nappe ([`cone_nappe`]).
    nappe: Option<(f64, f64)>,
}

impl fmt::Debug for FaceProjector<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FaceProjector")
            .field("face", &self.face_id)
            .field("edges", &self.edges.iter().map(|e| &e.id).collect::<Vec<_>>())
            .field("vertices", &self.vertices.iter().map(|v| &v.0).collect::<Vec<_>>())
            .field("patches", &self.patches.as_ref().map(patch::Patches::len))
            .finish()
    }
}

/// Lipschitz bound `2 p (w_max / w_min) diam / dmin` of a NURBS curve or of one direction of
/// a NURBS surface (`diam` the diagonal of the control points' box, `dmin` the least positive
/// `knot[i + p] - knot[i]`).
fn nurbs_lip(degree: usize, knots: &[f64], ctrl: &[[f64; 3]], weights: Option<&[f64]>) -> Result<f64, FaceError> {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for c in ctrl {
        for k in 0..3 {
            if c[k] < lo[k] {
                lo[k] = c[k];
            }
            if c[k] > hi[k] {
                hi[k] = c[k];
            }
        }
    }
    let diam = norm3(sub3(hi, lo))?;
    let mut dmin = f64::INFINITY;
    for i in 0..knots.len().saturating_sub(degree) {
        let (Some(&a), Some(&b)) = (knots.get(i), knots.get(i + degree)) else { continue };
        let d = b - a;
        if d > 0.0 && d < dmin {
            dmin = d;
        }
    }
    let (mut wmin, mut wmax) = (1.0, 1.0);
    if let Some(ws) = weights {
        wmin = f64::INFINITY;
        wmax = 0.0;
        for &w in ws {
            if w < wmin {
                wmin = w;
            }
            wmax = fmax(wmax, w);
        }
    }
    let l = ((2.0 * degree as f64) * (wmax / wmin)) * (diam / dmin);
    if l.is_finite() {
        Ok(l * LIPSCHITZ_INFLATE)
    } else {
        Err(FaceError::NonFinite)
    }
}

/// `(Lu, Lv)` with `|S_u| <= Lu`, `|S_v| <= Lv` where `v` lies in `[vlo, vhi]`.
fn surface_lip(s: SurfRef<'_>, vlo: f64, vhi: f64) -> Result<(f64, f64), FaceError> {
    Ok(match s {
        SurfRef::Analytic(a) => match a {
            AnalyticSurface::Plane(_) => (1.0, 1.0),
            AnalyticSurface::Cylinder(c) => (c.radius(), 1.0),
            AnalyticSurface::Cone(c) => {
                let t = num(fid_num::f::tan(c.half_angle()))?;
                let r0 = c.radius();
                let lu = fmax((r0 + vlo * t).abs(), (r0 + vhi * t).abs());
                (lu, hyp(1.0, t)?)
            }
            AnalyticSurface::Sphere(sp) => (sp.radius(), sp.radius()),
            AnalyticSurface::Torus(t) => {
                let (big, small) = t.radii();
                (big + small, small)
            }
        },
        SurfRef::Nurbs(n) => {
            let w = n.weights();
            (
                nurbs_lip(n.degree_u(), n.knots_u().as_slice(), n.ctrl(), w)?,
                nurbs_lip(n.degree_v(), n.knots_v().as_slice(), n.ctrl(), w)?,
            )
        }
    })
}

/// Pcurve position and derivatives at `t`.
fn pcurve_eval(c: &Curve2, t: f64) -> Result<[[f64; 2]; 3], FaceError> {
    if let Some((o, d)) = c.as_line() {
        return Ok([[o[0] + t * d[0], o[1] + t * d[1]], d, [0.0, 0.0]]);
    }
    let n = c.as_nurbs().ok_or(FaceError::NonFinite)?;
    let e = n.eval(t, 2).map_err(|_| FaceError::NonFinite)?;
    let (Some(d1), Some(d2)) = (e.d1, e.d2) else { return Err(FaceError::NonFinite) };
    Ok([[e.p[0], e.p[1]], [d1[0], d1[1]], [d2[0], d2[1]]])
}

/// `S o c` and its first two derivatives at `t`.
fn on_surface_eval(s: &dyn Surface, c: &Curve2, t: f64) -> Result<curve::Eval3, FaceError> {
    let [uv, d, dd] = pcurve_eval(c, t)?;
    let e = s.eval(uv[0], uv[1], 2).map_err(|_| FaceError::NonFinite)?;
    let (Some(su), Some(sv), Some(suu), Some(suv), Some(svv)) = (e.su, e.sv, e.suu, e.suv, e.svv) else {
        return Err(FaceError::NonFinite);
    };
    let c1 = core::array::from_fn(|k| d[0] * su[k] + d[1] * sv[k]);
    let c2 = core::array::from_fn(|k| {
        let a = (d[0] * d[0]) * suu[k] + (2.0 * (d[0] * d[1])) * suv[k];
        let b = (d[1] * d[1]) * svv[k];
        ((a + b) + dd[0] * su[k]) + dd[1] * sv[k]
    });
    Ok([e.p, c1, c2])
}

/// Lipschitz bound of `S o c` over `[t0, t1]`.
fn on_surface_lip(s: SurfRef<'_>, c: &Curve2, t0: f64, t1: f64) -> Result<f64, FaceError> {
    let (cu, cv, vlo, vhi) = if let Some((o, d)) = c.as_line() {
        let va = o[1] + t0 * d[1];
        let vb = o[1] + t1 * d[1];
        let (lo, hi) = if va < vb { (va, vb) } else { (vb, va) };
        (d[0].abs(), d[1].abs(), lo, hi)
    } else {
        let n = c.as_nurbs().ok_or(FaceError::NonFinite)?;
        let l = nurbs_lip(n.degree(), n.knots().as_slice(), n.ctrl(), n.weights())?;
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for p in n.ctrl() {
            if p[1] < lo {
                lo = p[1];
            }
            if p[1] > hi {
                hi = p[1];
            }
        }
        (l, l, lo, hi)
    };
    let (lu, lv) = surface_lip(s, vlo, vhi)?;
    let l = lu * cu + lv * cv;
    if l.is_finite() {
        Ok(l * LIPSCHITZ_INFLATE)
    } else {
        Err(FaceError::NonFinite)
    }
}

/// A pole point of a NURBS face and its surface parameters.
type Pole = ([f64; 3], [f64; 2]);

/// A boundary line of a NURBS domain: direction of the fixed parameter, its value, the range
/// of the other parameter and the control points on the line.
type DomainLine = (usize, f64, [f64; 2], Vec<Option<[f64; 3]>>);

/// Pole points of a NURBS face: a boundary line of the parameter domain whose control
/// points all coincide (within `2^-40` of the largest coordinate) is a single point of the
/// surface; it belongs to the face when a trimming segment ends on that line (within
/// `2^-40` of the domain width). Returned with its parameters (the line's midpoint).
fn pole_lines(n: &NurbsSurface, trim: &TrimIndex) -> Result<Vec<Pole>, FaceError> {
    const REL: f64 = 1.0 / 1_099_511_627_776.0;
    let (n_u, n_v) = n.shape();
    let ((u0, u1), (v0, v1)) = n.domain();
    let ctrl = n.ctrl();
    let mut scale = 0.0;
    for c in ctrl {
        for x in c {
            scale = fmax(scale, x.abs());
        }
    }
    let at = |i: usize, j: usize| -> Option<[f64; 3]> { ctrl.get(i * n_v + j).copied() };
    let mut out = Vec::new();
    // (direction of the fixed parameter, its value, the other range, control points)
    let lines: [DomainLine; 4] = [
        (0, u0, [v0, v1], (0..n_v).map(|j| at(0, j)).collect()),
        (0, u1, [v0, v1], (0..n_v).map(|j| at(n_u.saturating_sub(1), j)).collect()),
        (1, v0, [u0, u1], (0..n_u).map(|i| at(i, 0)).collect()),
        (1, v1, [u0, u1], (0..n_u).map(|i| at(i, n_v.saturating_sub(1))).collect()),
    ];
    for (dir, value, other, pts) in lines {
        let Some(Some(first)) = pts.first().copied() else { continue };
        let mut degenerate = true;
        for pt in &pts {
            let Some(pt) = pt else { return Err(FaceError::NonFinite) };
            for (a, b) in pt.iter().zip(first.iter()) {
                if (a - b).abs() > REL * scale {
                    degenerate = false;
                }
            }
        }
        if !degenerate {
            continue;
        }
        let width = if dir == 0 { u1 - u0 } else { v1 - v0 };
        let touched = trim
            .segments()
            .iter()
            .any(|g| (g.a[dir] - value).abs() <= REL * width || (g.b[dir] - value).abs() <= REL * width);
        if touched {
            let m = other[0] + (other[1] - other[0]) * 0.5;
            let uv = if dir == 0 { [value, m] } else { [m, value] };
            let pt = n.eval(uv[0], uv[1], 0).map_err(|_| FaceError::NonFinite)?.p;
            out.push((pt, uv));
        }
    }
    Ok(out)
}

impl<'a> FaceProjector<'a> {
    /// Prepares `face` of `body`, whose pcurves [`derive_pcurves`] gave as `pcurves`.
    pub fn new(body: &'a Body, pcurves: &Pcurves, face: FaceIx) -> Result<FaceProjector<'a>, FaceError> {
        let f = body.face(face).ok_or(FaceError::UnknownFace)?;
        let trim = TrimIndex::build(body, pcurves, face)?;
        let surf = match (f.surface().as_analytic(), f.surface().as_nurbs()) {
            (Some(a), _) => SurfRef::Analytic(a),
            (None, Some(n)) => SurfRef::Nurbs(n),
            (None, None) => return Err(Unsupported::Surface.into()),
        };
        let patches = match surf {
            SurfRef::Nurbs(n) => Some(patch::Patches::new(n)?),
            SurfRef::Analytic(_) => None,
        };
        // Uses of each edge by this face, with the first coedge's pcurve.
        let mut uses: Vec<(EdgeIx, usize, Option<&'a Curve2>)> = Vec::new();
        for &lx in f.loops() {
            let lp = body.r#loop(lx).ok_or(FaceError::UnknownFace)?;
            for &cx in lp.coedges() {
                let co = body.coedge(cx).ok_or(FaceError::UnknownFace)?;
                match uses.iter_mut().find(|u| u.0 == co.edge()) {
                    Some(u) => u.1 += 1,
                    None => uses.push((co.edge(), 1, co.pcurve())),
                }
            }
        }
        let s_dyn = surf.dyn_surface();
        let mut edges: Vec<BEdge<'a>> = Vec::new();
        let mut corner_ix: Vec<VertexIx> = Vec::new();
        let nurbs = matches!(surf, SurfRef::Nurbs(_));
        let mut seams: Vec<BEdge<'a>> = Vec::new();
        let mut poles: Vec<Pole> = Vec::new();
        for &(ex, count, pc) in &uses {
            let e = body.edge(ex).ok_or(FaceError::UnknownFace)?;
            let range = e.param_range();
            let closed = e.start() == e.end();
            let id = e.id().clone();
            let bounds = e.curve().and_then(|c| match (c.as_analytic(), c.as_nurbs()) {
                (Some(a), _) => bounds::EdgeBox::analytic(a, range),
                (None, n) => n.and_then(bounds::EdgeBox::nurbs),
            });
            let places = curve::Places::default();
            let (geom, lip) = match e.curve() {
                Some(cd) => match (cd.as_analytic(), cd.as_nurbs()) {
                    (Some(AnalyticCurve::Line(l)), _) => (Geom::Line(l), 1.0),
                    (Some(AnalyticCurve::Circle(c)), _) => (Geom::Circle(c), c.radius()),
                    (Some(AnalyticCurve::Ellipse(el)), _) => {
                        let (a, b) = el.semi_axes();
                        (Geom::Curve(el as &(dyn Curve + Sync)), fmax(a, b) * LIPSCHITZ_INFLATE)
                    }
                    (None, Some(n)) => {
                        let l = nurbs_lip(n.degree(), n.knots().as_slice(), n.ctrl(), n.weights())?;
                        (Geom::Curve(n as &(dyn Curve + Sync)), l)
                    }
                    (None, None) => return Err(FaceError::NoEdgeGeometry { edge: id }),
                },
                None => {
                    let pc = pc.ok_or_else(|| FaceError::NoEdgeGeometry { edge: id.clone() })?;
                    if closed && count < 2 {
                        let vp = body.vertex(e.start()).ok_or(FaceError::UnknownFace)?.point();
                        let mut pole = true;
                        for k in 0..5 {
                            let t = range[0] + ((range[1] - range[0]) * k as f64) / 4.0;
                            let c = on_surface_eval(s_dyn, pc, t)?[0];
                            if norm3(sub3(c, vp))? > DEFAULT_TOL_M {
                                pole = false;
                            }
                        }
                        if pole {
                            // A pole: a single point, not boundary; on a NURBS face a point
                            // candidate (where the surface is not smooth).
                            if nurbs {
                                poles.push((vp, pcurve_eval(pc, range[0])?[0]));
                            }
                            continue;
                        }
                    }
                    (Geom::OnSurface(pc), on_surface_lip(surf, pc, range[0], range[1])?)
                }
            };
            if count >= 2 {
                // A seam: crossed, not boundary; on a NURBS face (which may be only C0 there)
                // a curve candidate over its whole range.
                if nurbs {
                    seams.push(BEdge { id, geom, range, closed: true, lip, bounds, places });
                }
                continue;
            }
            if !closed {
                for v in [e.start(), e.end()] {
                    if !corner_ix.contains(&v) {
                        corner_ix.push(v);
                    }
                }
            }
            edges.push(BEdge { id, geom, range, closed, lip, bounds, places });
        }
        seams.sort_by(|a, b| a.id.cmp(&b.id));
        if let SurfRef::Nurbs(n) = surf {
            for (pt, uv) in pole_lines(n, &trim)? {
                let mut dup = false;
                for (o, _) in &poles {
                    if norm3(sub3(*o, pt))? <= DEFAULT_TOL_M {
                        dup = true;
                    }
                }
                if !dup {
                    poles.push((pt, uv));
                }
            }
        }
        edges.sort_by(|a, b| a.id.cmp(&b.id));
        let mut vertices: Vec<(TopologyId, [f64; 3])> = Vec::with_capacity(corner_ix.len());
        for vx in corner_ix {
            let v = body.vertex(vx).ok_or(FaceError::UnknownFace)?;
            vertices.push((v.id().clone(), v.point()));
        }
        vertices.sort_by(|a, b| a.0.cmp(&b.0));
        let nappe = match surf {
            SurfRef::Analytic(AnalyticSurface::Cone(c)) => cone_nappe(&trim, c.radius(), c.half_angle()),
            _ => None,
        };
        let inverter = f.surface().as_nurbs().map(SurfaceInverter::new);
        let face_id = f.id().clone();
        Ok(FaceProjector { face_id, trim, surf, inverter, patches, edges, vertices, seams, poles, nappe })
    }

    /// The face's topology ID.
    pub fn face_id(&self) -> &TopologyId {
        &self.face_id
    }

    /// IDs of the boundary edges, ascending.
    pub fn boundary_edges(&self) -> Vec<&TopologyId> {
        self.edges.iter().map(|e| &e.id).collect()
    }

    /// IDs of the boundary vertices (corners), ascending.
    pub fn boundary_vertices(&self) -> Vec<&TopologyId> {
        self.vertices.iter().map(|v| &v.0).collect()
    }

    /// Number of Bézier patches of a NURBS face (`None` for an analytic face).
    pub fn patch_count(&self) -> Option<usize> {
        self.patches.as_ref().map(patch::Patches::len)
    }

    /// Trim test of an interior candidate at `uv` with foot `x`: Inside is kept, Outside
    /// dropped, OnBoundary decided by [`Self::band_side`].
    ///
    /// When the band search exceeds its budget ([`TrimError::Budget`], e.g. next to a sphere
    /// pole, whose coedge is part of the trim boundary of record but is a single point) and
    /// the candidate is farther than `2 tol` from every boundary edge and corner, the
    /// classification is repeated with the band half that distance: Inside or OnBoundary
    /// (the band then meets only a boundary that is not an edge, a pole) keep it.
    fn inside(&self, uv: [f64; 2], x: [f64; 3], tol: f64) -> Result<bool, FaceError> {
        if let Some((va, side)) = self.nappe {
            if (uv[1] - va) * side < 0.0 {
                return Ok(false);
            }
        }
        match classify_uv(&self.trim, uv[0], uv[1], tol) {
            Ok(TrimClass::Inside) => Ok(true),
            Ok(TrimClass::Outside) => Ok(false),
            Ok(TrimClass::OnBoundary) => self.band_side(uv, x, tol),
            Err(TrimError::Budget) => {
                let d = self.nearest_boundary(x)?.map_or(f64::INFINITY, |n| n.0);
                if d.is_nan() || d <= 2.0 * tol {
                    return Err(TrimError::Budget.into());
                }
                let wide = if d.is_finite() { d * 0.5 } else { 1.0 };
                Ok(!matches!(classify_uv(&self.trim, uv[0], uv[1], wide)?, TrimClass::Outside))
            }
            Err(e) => Err(e.into()),
        }
    }

    /// The nearest boundary point of `x` and its distance; a corner before an edge as near
    /// (`None` without edges and corners).
    fn nearest_boundary(&self, x: [f64; 3]) -> Result<Option<(f64, Near<'_, 'a>)>, FaceError> {
        let mut near: Option<(f64, Near<'_, 'a>)> = None;
        let mut searched = Self::start(&self.edges, x)?;
        for (_, pt) in &self.vertices {
            searched.know(norm3(sub3(*pt, x))?);
        }
        self.search(&self.edges, x, &mut searched, f64::INFINITY)?;
        for (e, f) in self.edges.iter().zip(&searched.feet) {
            if let Some((d, f)) = *f {
                if near.as_ref().map_or(true, |n| d < n.0) {
                    near = Some((d, Near::Edge(e, f)));
                }
            }
        }
        for (_, pt) in &self.vertices {
            let d = norm3(sub3(*pt, x))?;
            if near.as_ref().map_or(true, |n| d <= n.0) {
                near = Some((d, Near::Corner(*pt)));
            }
        }
        Ok(near)
    }

    /// Before any edge is searched: the bounds of their boxes.
    fn start(edges: &[BEdge<'a>], q: [f64; 3]) -> Result<Searched, FaceError> {
        let open = edges
            .iter()
            .map(|e| e.bounds.as_ref().map_or(Ok(f64::NEG_INFINITY), |b| b.below(q)).map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Searched { feet: vec![None; open.len()], open, least: f64::INFINITY })
    }

    /// Searches the edges, the nearest box first, until each one left is farther than `limit` or than the least
    /// distance known (see `bounds`).
    fn search(&self, edges: &[BEdge<'a>], q: [f64; 3], s: &mut Searched, limit: f64) -> Result<(), FaceError> {
        let ties = (self.edges.len() + self.seams.len() + self.vertices.len() + self.poles.len() + 4) as f64;
        loop {
            let mut next: Option<(f64, usize)> = None;
            for (k, lb) in s.open.iter().enumerate() {
                if let Some(lb) = *lb {
                    if next.map_or(true, |n| lb < n.0) {
                        next = Some((lb, k));
                    }
                }
            }
            let Some((lb, k)) = next else { return Ok(()) };
            let far = if s.least < limit { s.least } else { limit } + ties * FACE_TIE_WINDOW_M;
            if lb > far {
                return Ok(());
            }
            let Some(e) = edges.get(k) else { return Ok(()) };
            let (open, foot) = match self.edge_foot(e, q, far)? {
                Edge::Beyond(lb) => (Some(lb), None),
                Edge::End => (None, None),
                Edge::Foot(f) => (None, Some((norm3(sub3(f.foot, q))?, f))),
            };
            if let Some((d, _)) = foot {
                s.know(d);
            }
            if let (Some(o), Some(f)) = (s.open.get_mut(k), s.feet.get_mut(k)) {
                *o = open;
                *f = foot;
            }
        }
    }

    /// Closest point on a boundary edge, unless all of it is farther than `limit`.
    fn edge_foot(&self, e: &BEdge<'a>, q: [f64; 3], limit: f64) -> Result<Edge, FaceError> {
        let [t0, t1] = e.range;
        let at_end = |t: f64| !e.closed && (t <= t0 || t >= t1);
        let (foot, t, uv) = match e.geom {
            Geom::Line(l) => {
                let t = l.placement().to_local(q).map_err(|_| FaceError::NonFinite)?[0];
                if at_end(t) {
                    return Ok(Edge::End);
                }
                (l.eval(t, 0).map_err(|_| FaceError::NonFinite)?.p, t, None)
            }
            Geom::Circle(c) => {
                let cf = c.invert(q).map_err(|_| FaceError::NonFinite)?;
                // Shift into [t0, t1] by whole periods.
                let n = -((cf.t - t0) / TAU).floor();
                let mut t = cf.t + n * TAU;
                if t < t0 {
                    t += TAU;
                }
                if t > t1 {
                    if e.closed {
                        t = t1;
                    } else {
                        return Ok(Edge::End);
                    }
                }
                if at_end(t) {
                    return Ok(Edge::End);
                }
                (cf.foot, cf.t, None)
            }
            Geom::Curve(c) => {
                let ev = |t: f64| -> Result<curve::Eval3, FaceError> {
                    let d = c.eval(t, 2).map_err(|_| FaceError::NonFinite)?;
                    let (Some(d1), Some(d2)) = (d.d1, d.d2) else { return Err(FaceError::NonFinite) };
                    Ok([d.p, d1, d2])
                };
                let cf = match curve::closest(&ev, &e.places, e.lip, [t0, t1], q, limit)? {
                    curve::Found::Foot(cf) => cf,
                    curve::Found::Beyond(lb) => return Ok(Edge::Beyond(lb)),
                };
                if at_end(cf.t) {
                    return Ok(Edge::End);
                }
                (cf.foot, cf.t, None)
            }
            Geom::OnSurface(pc) => {
                let s = self.surf.dyn_surface();
                let ev = |t: f64| on_surface_eval(s, pc, t);
                let cf = match curve::closest(&ev, &e.places, e.lip, [t0, t1], q, limit)? {
                    curve::Found::Foot(cf) => cf,
                    curve::Found::Beyond(lb) => return Ok(Edge::Beyond(lb)),
                };
                if at_end(cf.t) {
                    return Ok(Edge::End);
                }
                let uv = pcurve_eval(pc, cf.t)?[0];
                (cf.foot, cf.t, Some(uv))
            }
        };
        Ok(Edge::Foot(EdgeFoot { foot, t, uv }))
    }

    /// Point and tangent of a boundary edge at `t`.
    fn edge_at(&self, e: &BEdge<'a>, t: f64) -> Result<[[f64; 3]; 2], FaceError> {
        let of = |c: &dyn Curve| {
            let d = c.eval(t, 1).map_err(|_| FaceError::NonFinite)?;
            Ok([d.p, d.d1.ok_or(FaceError::NonFinite)?])
        };
        match e.geom {
            Geom::Line(l) => of(l),
            Geom::Circle(c) => of(c),
            Geom::Curve(c) => of(c),
            Geom::OnSurface(pc) => on_surface_eval(self.surf.dyn_surface(), pc, t).map(|[p, d, _]| [p, d]),
        }
    }

    /// Unit `N x T` at the point with surface parameters `uv` and edge tangent `t`; `None`
    /// where the normal or the tangent is not defined.
    fn across(&self, uv: [f64; 2], t: [f64; 3]) -> Result<Option<[f64; 3]>, FaceError> {
        let Some(n) = self.surf.dyn_surface().normal(uv[0], uv[1]).map_err(|_| FaceError::NonFinite)? else {
            return Ok(None);
        };
        let c = [n[1] * t[2] - n[2] * t[1], n[2] * t[0] - n[0] * t[2], n[0] * t[1] - n[1] * t[0]];
        let l = norm3(c)?;
        Ok((l > 0.0).then(|| c.map(|x| x / l)))
    }

    /// Whether the face holds the point of its surface next to `y` in space; `None` in the
    /// band `tol` of the boundary. The search budget is an error. With `reach`, the distance of
    /// `y` from the boundary, the face does not hold a `y` past the end of the surface.
    fn holds(&self, y: [f64; 3], tol: f64, reach: Option<f64>) -> Result<Option<bool>, FaceError> {
        let uv = self.uv_of(y)?;
        if let Some(reach) = reach {
            let p = self.surf.dyn_surface().eval(uv[0], uv[1], 0).map_err(|_| FaceError::NonFinite)?.p;
            if norm3(sub3(p, y))? > 0.5 * reach {
                return Ok(Some(false));
            }
        }
        if self.nappe.is_some_and(|(va, side)| (uv[1] - va) * side < 0.0) {
            return Ok(Some(false));
        }
        match classify_uv(&self.trim, uv[0], uv[1], tol) {
            Ok(TrimClass::Inside) => Ok(Some(true)),
            Ok(TrimClass::Outside) => Ok(Some(false)),
            Ok(TrimClass::OnBoundary) | Err(TrimError::OutsideDomain { .. }) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// The side of edge `e` the face lies on (module docs): the sign of its direction along
    /// `N x T`, `None` when no distance tells.
    fn edge_side(&self, e: &BEdge<'a>, tol: f64) -> Result<Option<f64>, FaceError> {
        let tm = e.range[0] + (e.range[1] - e.range[0]) * 0.5;
        let [c, t] = self.edge_at(e, tm)?;
        let uv = match e.geom {
            Geom::OnSurface(pc) => pcurve_eval(pc, tm)?[0],
            _ => self.uv_of(c)?,
        };
        let Some(a) = self.across(uv, t)? else { return Ok(None) };
        for k in REACH {
            let at = |s: f64| self.holds(core::array::from_fn(|i| c[i] + (s * (k * tol)) * a[i]), tol, Some(k * tol));
            let (plus, minus) = match (at(1.0), at(-1.0)) {
                (Err(FaceError::Trim(TrimError::Budget)), _) | (_, Err(FaceError::Trim(TrimError::Budget))) => continue,
                (p, m) => (p?, m?),
            };
            match (plus, minus) {
                (Some(true), Some(false)) => return Ok(Some(1.0)),
                (Some(false), Some(true)) => return Ok(Some(-1.0)),
                _ => {}
            }
        }
        Ok(None)
    }

    /// The side of `x`, whose nearest boundary point is the corner `c` at distance `d`.
    fn corner_side(&self, x: [f64; 3], c: [f64; 3], d: f64, tol: f64) -> Result<bool, FaceError> {
        let mut budget = false;
        for k in REACH {
            let s = (k * tol) / d;
            match self.holds(core::array::from_fn(|i| c[i] + s * (x[i] - c[i])), (k * tol) * 0.25, None) {
                Ok(Some(side)) => return Ok(side),
                Ok(None) => {}
                Err(FaceError::Trim(TrimError::Budget)) => budget = true,
                Err(e) => return Err(e),
            }
        }
        Err(if budget { TrimError::Budget.into() } else { FaceError::Side })
    }

    /// Whether an interior candidate at `uv` (foot `x`) that the trim classification puts in
    /// the boundary band lies inside the face (REQ-002 refinement, module docs). The nearest
    /// boundary point `c` of `x` is found on the exact edges and corners. Without one, within
    /// [`SIDE_FLOOR_M`] of it, or beyond the reach of the band, which then met a slit or a pole,
    /// the candidate is kept. In the last resort, the parameters `uv_c + s (uv - uv_c)`, periodic
    /// differences are reduced to half a period, and the side counts only when `uv_c - s (uv - uv_c)`
    /// lies on the other: on a face narrower than the band both may lie past it.
    fn band_side(&self, uv: [f64; 2], x: [f64; 3], tol: f64) -> Result<bool, FaceError> {
        let Some((d, near)) = self.nearest_boundary(x)? else { return Ok(true) };
        if d <= SIDE_FLOOR_M || d > 2.0 * fmax(tol, DEFAULT_TOL_M) {
            return Ok(true);
        }
        let (e, f) = match near {
            Near::Corner(c) => return self.corner_side(x, c, d, tol),
            Near::Edge(e, f) => (e, f),
        };
        let uc = match f.uv {
            Some(uv) => uv,
            None => self.uv_of(f.foot)?,
        };
        if let Some(a) = self.across(uc, self.edge_at(e, f.t)?[1])? {
            // `x - c` is across the edge but for its curvature: a smaller part is no answer.
            let h = dot3(sub3(x, f.foot), a);
            if h.abs() >= 0.5 * d {
                if let Some(side) = self.edge_side(e, tol)? {
                    return Ok(h * side > 0.0);
                }
            }
        }
        let periods = self.periods();
        let w: [f64; 2] = core::array::from_fn(|i| {
            let mut dw = uv[i] - uc[i];
            if let Some(pd) = periods[i] {
                let k = (dw / pd + 0.5).floor();
                dw -= k * pd;
            }
            dw
        });
        for k in REACH {
            let sc = (k * tol) / d;
            let at = |s: f64| classify_uv(&self.trim, uc[0] + s * w[0], uc[1] + s * w[1], tol);
            // Across a face narrower than this both sides are outside: that says nothing.
            match (at(sc), at(0.0 - sc)) {
                (Ok(TrimClass::Inside), Ok(TrimClass::Outside) | Err(TrimError::OutsideDomain { .. })) => {
                    return Ok(true)
                }
                (Ok(TrimClass::Outside), Ok(TrimClass::Inside)) => return Ok(false),
                (Ok(_) | Err(TrimError::OutsideDomain { .. }), Ok(_) | Err(TrimError::OutsideDomain { .. })) => {}
                (Err(e), _) | (_, Err(e)) => return Err(e.into()),
            }
        }
        Err(FaceError::Side)
    }

    /// Periods of the surface parameters (`None` where not periodic).
    fn periods(&self) -> [Option<f64>; 2] {
        match self.surf {
            SurfRef::Analytic(a) => match a {
                AnalyticSurface::Plane(_) => [None, None],
                AnalyticSurface::Torus(_) => [Some(TAU), Some(TAU)],
                _ => [Some(TAU), None],
            },
            SurfRef::Nurbs(n) => {
                let ((u0, u1), (v0, v1)) = n.domain();
                [n.periodic_u().then_some(u1 - u0), n.periodic_v().then_some(v1 - v0)]
            }
        }
    }

    /// Surface parameters of a point on the face surface.
    fn uv_of(&self, foot: [f64; 3]) -> Result<[f64; 2], FaceError> {
        match self.surf {
            SurfRef::Analytic(s) => {
                let f = s.invert(foot).map_err(|_| FaceError::NonFinite)?;
                Ok([f.u, f.v])
            }
            SurfRef::Nurbs(s) => {
                match self.inverter.as_ref().map_or_else(|| invert_surface(s, foot), |i| i.invert(foot)) {
                    Ok(i) => Ok([i.u, i.v]),
                    Err(InvertError::NonConvergence { best }) => Ok([best.u, best.v]),
                    Err(_) => Err(FaceError::NonFinite),
                }
            }
        }
    }

    /// Stationary points of the distance on an analytic surface (module docs).
    fn analytic_points(s: &AnalyticSurface, q: [f64; 3]) -> Result<Vec<[f64; 2]>, FaceError> {
        let local = |pl: &fid_geo_nurbs::Placement| pl.to_local(q).map_err(|_| FaceError::NonFinite);
        let ring = |v: f64, out: &mut Vec<[f64; 2]>| {
            for k in 0..RING {
                out.push([(TAU * k as f64) / RING as f64, v]);
            }
        };
        let atan2 = |y: f64, x: f64| num(fid_num::f::atan2(y, x));
        let mut out = Vec::new();
        match s {
            AnalyticSurface::Plane(p) => {
                let l = local(p.placement())?;
                out.push([l[0], l[1]]);
            }
            AnalyticSurface::Cylinder(c) => {
                let [x, y, z] = local(c.placement())?;
                let rho = hyp(x, y)?;
                let dn = hyp(rho, z)?;
                if rho > AXIS_REL * dn {
                    let phi = wrap(atan2(y, x)?);
                    out.push([phi, z]);
                    out.push([wrap(phi + PI), z]);
                } else {
                    ring(z, &mut out);
                }
            }
            AnalyticSurface::Sphere(sp) => {
                let [x, y, z] = local(sp.placement())?;
                let rho = hyp(x, y)?;
                let dn = hyp(rho, z)?;
                if dn == 0.0 {
                    for j in -3i32..=3 {
                        ring((FRAC_PI_2 * j as f64) / 4.0, &mut out);
                    }
                    out.push([0.0, FRAC_PI_2]);
                    out.push([0.0, -FRAC_PI_2]);
                } else if rho > AXIS_REL * dn {
                    let phi = wrap(atan2(y, x)?);
                    out.push([phi, atan2(z, rho)?]);
                    out.push([wrap(phi + PI), atan2(-z, rho)?]);
                } else {
                    out.push([0.0, FRAC_PI_2]);
                    out.push([0.0, -FRAC_PI_2]);
                }
            }
            AnalyticSurface::Cone(c) => {
                let [x, y, z] = local(c.placement())?;
                let t = num(fid_num::f::tan(c.half_angle()))?;
                let r0 = c.radius();
                let tt = 1.0 + t * t;
                let rho = hyp(x, y)?;
                let dn = hyp(rho, z)?;
                if rho > AXIS_REL * dn {
                    let phi = wrap(atan2(y, x)?);
                    out.push([phi, (z + t * (rho - r0)) / tt]);
                    out.push([wrap(phi + PI), (z + t * (-rho - r0)) / tt]);
                } else {
                    ring((z - t * r0) / tt, &mut out);
                }
                out.push([0.0, -r0 / t]);
            }
            AnalyticSurface::Torus(tr) => {
                let [x, y, z] = local(tr.placement())?;
                let (big, _) = tr.radii();
                let rho = hyp(x, y)?;
                let dn = hyp(rho, z)?;
                let tube = |a: f64, u: Option<f64>, out: &mut Vec<[f64; 2]>| -> Result<(), FaceError> {
                    let w = hyp(a - big, z)?;
                    let vs: Vec<f64> = if w > AXIS_REL * (big + dn) {
                        let vn = wrap(atan2(z, a - big)?);
                        vec![vn, wrap(vn + PI)]
                    } else {
                        (0..RING).map(|k| (TAU * k as f64) / RING as f64).collect()
                    };
                    for v in vs {
                        match u {
                            Some(u) => out.push([u, v]),
                            None => ring(v, out),
                        }
                    }
                    Ok(())
                };
                if rho > AXIS_REL * dn {
                    let phi = wrap(atan2(y, x)?);
                    tube(rho, Some(phi), &mut out)?;
                    tube(-rho, Some(wrap(phi + PI)), &mut out)?;
                } else {
                    tube(0.0, None, &mut out)?;
                }
            }
        }
        Ok(out)
    }

    /// The closest point of the trimmed face to `p` (REQ-001 to REQ-006).
    pub fn project(&self, p: [f64; 3], opts: FaceQueryOptions) -> Result<FaceProjection, FaceError> {
        if !p.iter().all(|x| x.is_finite()) {
            return Err(FaceError::NonFiniteQuery);
        }
        let tol = opts.topo_tol_m;
        if !(tol.is_finite() && tol > 0.0) {
            return Err(FaceError::BadOptions);
        }
        if let Some(m) = opts.max_distance {
            if m.is_nan() || m < 0.0 {
                return Err(FaceError::BadOptions);
            }
        }
        let offer = |best: &mut Option<Cand>, c: Cand| {
            let take = match best {
                None => true,
                Some(b) => c.better_than(b),
            };
            if take {
                *best = Some(c);
            }
        };
        let mut corners = Vec::with_capacity(self.vertices.len());
        let mut known = f64::INFINITY;
        for (k, (_, pt)) in self.vertices.iter().enumerate() {
            let c = Cand { distance: norm3(sub3(*pt, p))?, foot: *pt, uv: None, feat: Feat::Vertex(k) };
            if c.distance < known {
                known = c.distance;
            }
            corners.push(c);
        }
        let mut poles = Vec::with_capacity(self.poles.len());
        for (pt, uv) in &self.poles {
            let c = Cand { distance: norm3(sub3(*pt, p))?, foot: *pt, uv: Some(*uv), feat: Feat::Interior };
            if c.distance < known {
                known = c.distance;
            }
            poles.push(c);
        }
        let mut edges = Self::start(&self.edges, p)?;
        let mut seams = Self::start(&self.seams, p)?;
        edges.know(known);
        // The best of the boundary (and of NURBS seams and poles, points of the face, not boundary) as far as
        // `limit`: every candidate at most that far off is among those that are compared.
        let mut boundary = |limit: f64| -> Result<Option<Cand>, FaceError> {
            self.search(&self.edges, p, &mut edges, limit)?;
            seams.know(edges.least);
            self.search(&self.seams, p, &mut seams, limit)?;
            let mut best = None;
            let of = |f: &Option<(f64, EdgeFoot)>, feat: Feat| {
                f.as_ref().map(|(distance, f)| Cand { distance: *distance, foot: f.foot, uv: f.uv, feat })
            };
            for c in edges.feet.iter().enumerate().filter_map(|(k, f)| of(f, Feat::Edge(k))) {
                offer(&mut best, c);
            }
            for c in &corners {
                offer(&mut best, c.clone());
            }
            for c in seams.feet.iter().filter_map(|f| of(f, Feat::Interior)) {
                offer(&mut best, c);
            }
            for c in &poles {
                offer(&mut best, c.clone());
            }
            Ok(best)
        };
        let mut best: Option<Cand> = None;
        let mut unresolved = false;
        match self.surf {
            SurfRef::Analytic(s) => {
                // As long as no point of the inside is kept, the boundary is searched as far as the next one only.
                let mut kept = false;
                for uv in Self::analytic_points(s, p)? {
                    let foot = s.eval(uv[0], uv[1], 0).map_err(|_| FaceError::NonFinite)?.p;
                    let c = Cand { distance: norm3(sub3(foot, p))?, foot, uv: Some(uv), feat: Feat::Interior };
                    if !kept {
                        best = boundary(c.distance)?;
                    }
                    // Only a point that could win is classified.
                    let could_win = best.as_ref().map_or(true, |b| c.better_than(b));
                    if could_win && self.inside(uv, foot, tol)? {
                        offer(&mut best, c);
                        kept = true;
                    }
                }
                if !kept {
                    best = boundary(opts.max_distance.unwrap_or(f64::INFINITY))?;
                }
            }
            SurfRef::Nurbs(s) => {
                best = boundary(opts.max_distance.unwrap_or(f64::INFINITY))?;
                let mut bound = best.as_ref().map_or(f64::INFINITY, |b| b.distance);
                if let Some(m) = opts.max_distance {
                    if m < bound {
                        bound = m;
                    }
                }
                if let Some(pt) = &self.patches {
                    let mut accept = |uv: [f64; 2], x: [f64; 3]| self.inside(uv, x, tol);
                    let found = pt.search(s, p, bound + FACE_TIE_WINDOW_M, &mut accept)?;
                    unresolved = found.unresolved;
                    for f in found.found {
                        offer(
                            &mut best,
                            Cand { distance: f.distance, foot: f.foot, uv: Some(f.uv), feat: Feat::Interior },
                        );
                    }
                }
            }
        }
        let Some(b) = best else { return Ok(FaceProjection::NoHit) };
        let uv = match b.uv {
            Some(uv) => uv,
            None => self.uv_of(b.foot)?,
        };
        let feature = match b.feat {
            Feat::Interior => FaceFeature::Interior,
            Feat::Edge(k) => FaceFeature::Edge(self.edges.get(k).map(|e| e.id.clone()).ok_or(FaceError::NonFinite)?),
            Feat::Vertex(k) => {
                FaceFeature::Vertex(self.vertices.get(k).map(|v| v.0.clone()).ok_or(FaceError::NonFinite)?)
            }
        };
        let hit = FaceHit { foot: b.foot, distance: b.distance, face: self.face_id.clone(), uv, feature };
        let beyond = opts.max_distance.is_some_and(|m| hit.distance > m);
        if unresolved {
            return Err(FaceError::NonConvergence { best: if beyond { None } else { Some(hit) } });
        }
        if beyond {
            return Ok(FaceProjection::NoHit);
        }
        Ok(FaceProjection::Hit(hit))
    }
}

/// The nappe of a cone face with radius `r0` at `v = 0` and half-angle `a`: `(v_apex, +1)`
/// when no trimming segment end of `trim` lies more than [`DEFAULT_TOL_M`] below `v_apex` along
/// the generators and some lies that far above, `(v_apex, -1)` for the mirror case, else `None`
/// (no segments, or segments on both nappes). `v_apex = -(r0 / tan a)`.
pub(crate) fn cone_nappe(trim: &TrimIndex, r0: f64, half_angle: f64) -> Option<(f64, f64)> {
    let ta = fid_num::f::tan(half_angle).ok()?;
    let va = -(r0 / ta);
    let slant = fid_num::f::hypot(1.0, ta).ok()?;
    if !(va.is_finite() && slant.is_finite()) {
        return None;
    }
    let (mut pos, mut neg) = (false, false);
    for s in trim.segments() {
        for v in [s.a[1], s.b[1]] {
            let along = (v - va) * slant;
            if along > DEFAULT_TOL_M {
                pos = true;
            } else if along < -DEFAULT_TOL_M {
                neg = true;
            }
        }
    }
    match (pos, neg) {
        (true, false) => Some((va, 1.0)),
        (false, true) => Some((va, -1.0)),
        _ => None,
    }
}

/// One candidate foot.
#[derive(Debug, Clone)]
struct Cand {
    distance: f64,
    foot: [f64; 3],
    uv: Option<[f64; 2]>,
    feat: Feat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Feat {
    Interior,
    /// Position in the ascending edge list.
    Edge(usize),
    /// Position in the ascending vertex list.
    Vertex(usize),
}

impl Feat {
    fn rank(self) -> (u8, usize) {
        match self {
            Feat::Interior => (0, 0),
            Feat::Edge(k) => (1, k),
            Feat::Vertex(k) => (2, k),
        }
    }
}

impl Cand {
    /// Tie rules: lower distance; within the tie window Interior < Edge < Vertex, then the
    /// lower ID; otherwise the earlier candidate stays.
    fn better_than(&self, b: &Cand) -> bool {
        if self.distance + FACE_TIE_WINDOW_M < b.distance {
            return true;
        }
        if b.distance + FACE_TIE_WINDOW_M < self.distance {
            return false;
        }
        let (ra, rb) = (self.feat.rank(), b.feat.rank());
        if ra != rb {
            return ra < rb;
        }
        self.distance < b.distance
    }
}

/// Derives the pcurves of `body` at [`DEFAULT_TOL_M`], prepares `face` and projects `p`
/// (the Build prompt's `project_face`). Use [`FaceProjector`] for many queries.
pub fn project_face(
    body: &Body,
    face: FaceIx,
    p: [f64; 3],
    opts: FaceQueryOptions,
) -> Result<FaceProjection, FaceError> {
    if !p.iter().all(|x| x.is_finite()) {
        return Err(FaceError::NonFiniteQuery);
    }
    let pc = derive_pcurves(body, DEFAULT_TOL_M).map_err(FaceError::Pcurve)?;
    FaceProjector::new(body, &pc, face)?.project(p, opts)
}
