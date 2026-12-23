//! Incident normals and angles for the signed distance to a B-rep body. Spec node
//! `GEO.DIST.FACE.INCID`.
//!
//! GEO.DIST.SIGN defines one pseudo-normal rule for meshes and CAD: the sign of
//! `(p - foot) . N`, with `N = sum angle_i normal_i` over the faces incident at the foot
//! ([`cad_sign`]). This module computes those inputs from the topology of a [`Body`] for a
//! [`FaceHit`] of GEO.DIST.FACE.ONE and signs it. [`Incid::new`] prepares a body once (its
//! [`Adjacency`] and its [`Pcurves`]); [`Incid::incident_at`] returns the incident normals and
//! angles; [`Incid::signed`] the signed distance.
//!
//! # Incident faces (REQ-001 to REQ-004)
//!
//! - **Interior foot:** the hit face's outward normal at the hit's `uv` (unit surface normal
//!   `Su x Sv / |Su x Sv|`, negated for a face of sense `Reversed`), angle `2 pi`.
//! - **Edge foot:** the edge must be used by exactly two coedges (two faces, or one face twice
//!   across a seam); one use is [`SignUndefined::Boundary`], more than two
//!   [`SignUndefined::NonManifold`] (REQ-004). The foot's parameter `t` on the edge comes from
//!   the edge's 3-D curve (GEO.NURBS.ANALYTIC closed form, or the certified GEO.NURBS.INVERT
//!   curve inversion), brought into the edge range; each coedge maps `t` to its face through
//!   its trim curve (GEO.CAD.TOPO.PCURVE: the imported pcurve at `t`, or the derived polyline
//!   interpolated linearly in `t`). Each face's outward normal there, angle `pi` each, in
//!   ascending (face ID, coedge ID) order.
//! - **Vertex foot:** every face around the vertex in ascending face ID order (REQ-003), with
//!   its outward normal at the vertex and its interior angle: the sum over the face's corners
//!   at the vertex (a loop's coedge ending at the vertex followed by the next coedge, which
//!   starts there) of the angle from the outgoing tangent `a` to the reversed incoming tangent
//!   `b`, both projected into the tangent plane, measured counter-clockwise about the outward
//!   normal `n`: `atan2(n . (a x b), a . b)`, moved into `(0, 2 pi]` (loops run with the face
//!   on their left seen from the outward normal, so a square's corner is `pi / 2` and a
//!   reflex corner more than `pi`). Every edge at the vertex must have two coedges, and the
//!   corners must link all of them into one fan, else the sign is undefined
//!   ([`SignUndefined::Boundary`], [`SignUndefined::NonManifold`],
//!   [`SignUndefined::NonManifoldVertex`]).
//!
//! **Pole coedges** (no 3-D curve, start vertex = end vertex, and the trim curve's surface
//! image at five parameters within [`DEFAULT_TOL_M`] of that vertex: the degenerate boundary
//! line of a sphere or NURBS pole) are not boundary: they are passed over when corners are
//! formed and are not counted as edges of the vertex.
//!
//! **Tangents** of a coedge at a vertex: the edge's 3-D curve derivative (times `-1` for a
//! coedge of sense `Reversed`), used when the curve passes within [`MAP_TOL_M`] of the vertex;
//! otherwise `Su du + Sv dv` from the trim curve's derivative. A tangent that is zero, or a
//! corner angle within [`ANGLE_EPS`] of `0` or `2 pi` (a cusp, or two coedges along one
//! generator, as at a cone apex), is [`SignUndefined::Degenerate`].
//!
//! **Seams of NURBS faces** (an edge whose two coedges both lie on the face): the surface may
//! be only C0 across it, so an interior foot of a NURBS face that lies on a seam (within
//! [`SEAM_TOL_M`] of its 3-D curve, or of the image of a line pcurve when the seam has no 3-D
//! curve) is signed by the edge rule, with both sides' normals. A seam that cannot be tested
//! exactly (its curve inversion is not certified near the foot, or it has only a NURBS pcurve
//! whose parameter box contains the foot's `uv`) gives [`SignUndefined::Degenerate`].
//! Analytic periodic surfaces are smooth across their seams and need no test.
//!
//! # Parameters on a face (fail closed)
//!
//! A `uv` taken from a trim curve or from the hit is accepted only when the surface point at
//! it lies within [`MAP_TOL_M`] of the foot (or vertex). Otherwise, or when no trim curve or
//! edge parameter is available (an edge without a 3-D curve, a coedge whose pcurve could not
//! be derived), the foot is inverted onto the face surface: closed form for analytic
//! surfaces, GEO.NURBS.INVERT for NURBS surfaces, accepted only when certified; an
//! uncertified answer is [`IncidError::Inversion`].
//!
//! An edge of an imported body can lie some micrometres off its faces. The inverted place is then the point
//! of the surface nearest to the foot, and how far that is from it is [`Incident::gap_m`]. It is accepted
//! up to [`Incid::gap_limit_m`], which grows with the body ([`GAP_REL`]); farther is
//! [`IncidError::Mapping`]. No normal is ever taken at an unverified place.
//!
//! # Edges off their faces
//!
//! The angle-weighted normal tells the side only of a point whose foot is the nearest point of the surface: seen
//! from the foot such a point lies between the normals there. An edge that stands `g` out of its face is the nearest
//! place also of points over that face, `d` high and up to `sqrt(2 d g)` beside the edge: 0.06 mm for 2 mm and a
//! gap of 1 micrometre. At a sharp edge the weighted normal can turn their sign round.
//!
//! [`Incid::incident_from`] therefore reads the side of the point off the faces themselves, each by the tangent
//! plane at its own place, not at the edge: at a convex edge or vertex a point is outside when it is beyond any of
//! the faces, at a concave one when it is beyond all, and where edges of both kinds meet by the nearest place of
//! the tangent cone. When the point lies over one of the faces, or all normals together say otherwise, only the
//! face that tells the side is given. Where the side cannot be told (both readings differ within the gap, a knife
//! edge, near the cone) there is no answer: [`IncidError::Mapping`], and [`SignStatus::Undecidable`] from
//! [`Incid::signed`]. Where all edges lie on their faces within [`DEFAULT_TOL_M`] the list is that of
//! [`Incid::incident_at`], unless its sign contradicts the faces.
//!
//! Near a sharp edge or vertex that lies off its faces the material (or the notch) is thinner than the gap: the walls
//! cross, and the nearest place can be on the part of a wall that the far wall cuts off. Such a place is behind the
//! far wall, and so is the point: anything of the true surface between them would be nearer. A foot within
//! [`CROSS_REACH`] times `g / sin a` of such an edge or vertex, `a` the least angle between two faces there, is
//! therefore held against the surfaces of the other faces there, themselves and not their tangent planes: behind one
//! of them at a convex edge or vertex the point is outside, at a concave one inside. Behind by more than twice the
//! gaps is no crossing but a bent wall. Where edges of both kinds meet, or within the gap of a foot on an edge, there
//! is no answer. `g` and `a` are the largest and the smallest at [`SHARP_PLACES`] places of the edge, \[unverified\]
//! between them.
//!
//! **Nearer than the gap** to a face or an edge there is no sure side at all, because edges and faces do not agree on
//! where the surface is. Such a point, with its foot on the edge or within [`SHARP_REACH`] gaps of it, has the
//! status [`SignStatus::Undecidable`] from [`Incid::signed`], and [`Incid::incident_from`] gives twice the gap as
//! [`Incident::gap_m`]: a value with the sign of these normals is uncertain by that. Everywhere else beside the
//! edge the value is uncertain by the gap. [`Signed::bound`] holds either.
//!
//! # Knives
//!
//! A groove that runs out tangent to a face leaves an edge where the two faces meet at angle 0. Their normals cancel
//! there, and the sum is rounding. Where the normals of two faces at an edge are opposite (the sine of their angle
//! up to 1e-3) the faces themselves are asked: a step from the edge into each of them, until each place is clearly
//! apart from the other face, by more than `s` = [`DEFAULT_TOL_M`] and twice the gaps. The first step is 64 `s`,
//! each next one four times as long, and none is longer than the narrower of the two faces reaches from there (its
//! edges at places closer and closer to their ends). If each place lies behind the other face, the material runs out there. It is thinner
//! there than any distance, so the edge is the nearest place of outer points only. If each lies before the other
//! face, it is a slit, and its edge is the nearest place of inner points. At a vertex the edges with such faces count
//! with that kind among the others, looked up 1/64 of the edge away from it. A foot inside a face counts as on the
//! knife when it is nearer to it than 64 [`DEFAULT_TOL_M`]: both faces are equally near there up to rounding.
//!
//! The side is told by the kind. Over one of the two faces its own normal is the outward direction, as anywhere. A
//! point ahead of the knife has none: [`Incid::incident_from`] then gives the side alone, [`FootSide::Known`].
//! Where the steps do not tell the kind, or the point is nearer than 16 gaps and [`DEFAULT_TOL_M`], the status is
//! [`SignStatus::Undecidable`], and so it is wherever the normals add up to less than 1e-12 of their sizes. That the
//! faces do not cross between two steps is \[unverified\]. At a vertex a face itself can have a corner of angle 0.
//! Where that is the end of one skin's knife the seam or the rim there tells the side; any other stays
//! [`SignUndefined::Degenerate`].
//!
//! # Degenerate normals (surface poles and apexes)
//!
//! A point is **near-degenerate** when `|Su x Sv| <= NEAR_REL Lu Lv` ([`NEAR_REL`] = 1e-6),
//! with `Lu`, `Lv` the face's derivative scales: plane `(1, 1)`, cylinder `(r, 1)`, sphere
//! `(r, r)`, torus `(R + r, r)`, cone `(L, hypot(1, tan a))` with `L` the largest of `|r0|`
//! and the distances of the face's vertices from the axis (1 m when both are zero), NURBS the
//! Lipschitz bounds `2 p (w_max / w_min) diam / dmin` of each direction; or where GEO.NURBS.EVAL
//! reports no normal. There the collapsing direction (the one whose derivative is smaller
//! against its scale; a point where neither is below `sqrt(NEAR_REL)` is a fold and is
//! [`SignUndefined::Degenerate`]) is sampled on a **ring** of [`RING`] + 1 parameters over its
//! domain, at an offset `d` = [`FALLBACK_REL`] = 1e-9 of the domain width (`1e-9 max(1, |x|)`
//! for an unbounded parameter) of the other parameter, on each side that lies in a bounded
//! domain and on the face's own sheet (the side where the face's trim curves lie, sampled at
//! five parameters per coedge; both sides when they lie on both, or the face has no loops, or
//! the offset direction is periodic). If every ring normal is regular and all lie within about
//! 1e-4 rad ([`RING_AGREE`]) of their mean (a sphere or NURBS pole), the mean is the normal and
//! [`Incident::fallback`] is set; if they disagree (a cone apex, where the normal turns with
//! the generator), the sign is [`SignUndefined::Degenerate`], never a guess.
//!
//! Past the apex the normal of a cone is that of the other nappe and points the opposite way. A tip vertex or
//! a rim that a file has there, on a face of the near nappe, gives [`SignUndefined::Degenerate`] as the apex does.
//! A face with more than a hundredth of its length on the far nappe has no normal of its own anywhere: a solid needs
//! one face on each nappe.
//!
//! # Determinism (D0, KNP-1)
//!
//! Binary64 `+ - * /` one operation at a time (no FMA, no `f64::min`/`max`), `hypot` and
//! `atan2` from `fid_num::f`, evaluation and inversion inside GEO.NURBS, IDs in their total
//! order, vectors only (no hash containers), every loop bounded by the body's size. Nothing
//! panics.

mod corner;
mod side;

use core::f64::consts::{FRAC_PI_2, PI, TAU};
use core::fmt;
use std::sync::OnceLock;

use fid_geo_cad::{
    derive_pcurves, AdjError, Adjacency, Body, Coedge, CoedgeIx, CurveDef, Edge, EdgeIx, EntityIx, Face, FaceIx,
    PcurveError, Pcurves, Sense, TopologyId, TrimCurve, TrimIndex, VertexIx, DEFAULT_TOL_M,
};
use fid_geo_nurbs::{invert_curve, invert_surface, AnalyticSurface, Curve, NurbsSurface, Surface};

use super::one::{normals_of, ConeNormals, FaceFeature, FaceHit};
use crate::sign::{cad_sign, SignError, SignStatus, SignUndefined, Signed};
use crate::FACE_REF_FOOT_TOL_M;
use corner::Part;
use side::{Around, Corner, Joint, Judge, Knife};

type V3 = [f64; 3];

/// Accuracy of a foot from GEO.DIST.FACE.ONE (its REQ-002, 1e-9 m \[unverified\]), passed to
/// [`cad_sign`] as the foot error: a query closer to the surface than about this is
/// [`SignStatus::Undecidable`] rather than guessed.
pub const FOOT_ERROR_M: f64 = FACE_REF_FOOT_TOL_M;

/// A `uv` is used for a normal only when its surface point lies within this distance of the
/// foot or vertex (metres) \[unverified\]; a derived pcurve is within 1e-8 m of its edge.
pub const MAP_TOL_M: f64 = 1e-6;

/// How far an edge may lie off its face, as a part of the diagonal of the box of the body's vertices; at least
/// [`MAP_TOL_M`] \[unverified\]: a chosen limit, 30 micrometres on a part of 300 mm.
pub const GAP_REL: f64 = 1e-4;

/// How many gaps from an edge off its faces a foot counts as beside it (module docs).
pub const SHARP_REACH: f64 = 4.0;

/// How many times `g / sin a` from a sharp edge or vertex off its faces a foot is held against the other walls there
/// (module docs).
pub const CROSS_REACH: f64 = 16.0;

/// Places at which an edge is measured for that.
pub const SHARP_PLACES: u32 = 33;

/// The first step from a knife into its faces, in tolerances (module docs).
const KNIFE_STEP: f64 = 64.0;

/// Normals whose sum is less than this part of what is added up tell no side.
const CANCELS: f64 = 1e-12;

/// How far along an edge, as a part of it, its kind is looked up for a knife at its end.
const KNIFE_ALONG: f64 = 1.0 / 64.0;

/// Parameter offset of the degenerate-normal fallback, relative to the domain width.
pub const FALLBACK_REL: f64 = 1e-9;

/// A point is near-degenerate when `|Su x Sv| <= NEAR_REL Lu Lv` (module docs).
pub const NEAR_REL: f64 = 1e-6;

/// Ring samples of the degenerate-normal rule are `RING + 1` parameters over the domain.
pub const RING: usize = 16;

/// Ring normals agree when each has a dot product of at least this with their mean unit
/// vector (an angle of about 1e-4 rad).
pub const RING_AGREE: f64 = 1.0 - 5e-9;

/// A corner angle within this of `0` or `2 pi` (radians, 2^-30) is degenerate.
pub const ANGLE_EPS: f64 = 1.0 / 1_073_741_824.0;

/// An interior foot of a NURBS face within this distance of a seam is on the seam (metres).
pub const SEAM_TOL_M: f64 = DEFAULT_TOL_M;

/// Parameters at which a pole coedge's trim curve is checked against its vertex.
const POLE_SAMPLES: usize = 5;

/// The `1 - (1 - x)` style inflation of every Lipschitz bound (`1 + 2^-20`).
const LIPSCHITZ_INFLATE: f64 = 1.0 + 1.0 / 1_048_576.0;

// ---------------------------------------------------------------- public types

/// One incident face at the foot: its outward unit normal and its weight (incident angle).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Incident {
    /// Outward unit normal (surface normal times face sense).
    pub normal: [f64; 3],
    /// Incident angle in radians, `0 < angle <= 2 pi`: `2 pi` interior, `pi` at an edge, the
    /// face's interior angle at a vertex.
    pub angle: f64,
    /// The normal came from the degenerate-normal fallback.
    pub fallback: bool,
    /// How far the foot is from the place of this face's surface where the normal is taken, metres: at an
    /// edge how far that lies off the face there. The distance at such a foot is uncertain by this much.
    /// [`Incid::incident_from`] gives twice the gap for a point nearer than the gap.
    pub gap_m: f64,
}

/// What tells the side of a point at its foot ([`Incid::incident_from`]).
#[derive(Debug, Clone, PartialEq)]
pub enum FootSide {
    /// The angle-weighted normal of these faces: it is the outward direction there.
    Normals(Vec<Incident>),
    /// The point is ahead of a knife (module docs). There is no outward direction there, but the side is known.
    Known {
        /// Outside of the material.
        outside: bool,
        /// The faces at the foot. Their normals cancel, or say something else than the side: they must not be
        /// added up.
        faces: Vec<Incident>,
    },
}

/// Why one point has no answer although the target and the query are sound: other points can have one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Unanswered {
    /// The search for the nearest point of a face did not converge, or its budget ran out.
    Search,
    /// The face is too narrow at its boundary to tell which side the point is on.
    Narrow,
    /// The edge at the nearest point lies too far off a face ([`Incid::gap_limit_m`]).
    EdgeOffFace,
}

impl Unanswered {
    /// Stable code: `search`, `narrow_face`, `edge_off_face`.
    pub const fn code(self) -> &'static str {
        match self {
            Unanswered::Search => "search",
            Unanswered::Narrow => "narrow_face",
            Unanswered::EdgeOffFace => "edge_off_face",
        }
    }
}

/// Why the incident normals could not be computed.
#[derive(Debug, Clone, PartialEq)]
pub enum IncidError {
    /// [`Incid::new`]: GEO.CAD.TOPO.PCURVE refused the body.
    Pcurve(PcurveError),
    /// [`Incid::from_parts`]: the pcurves do not belong to the adjacency's body.
    BadPcurves,
    /// The hit has a NaN or infinite foot, `uv` or distance, or a negative distance.
    NonFiniteHit,
    /// The hit's face is not a face of the body.
    UnknownFace { face: TopologyId },
    /// The hit's edge or vertex is not an edge or vertex of the hit's face.
    NotOnFace { entity: TopologyId },
    /// An adjacency query refused an ID.
    Adjacency(AdjError),
    /// The foot could not be inverted onto the face surface with a certified answer.
    Inversion { face: TopologyId },
    /// No `uv` on the face reproduces the foot (or vertex) within [`Incid::gap_limit_m`].
    Mapping { face: TopologyId, deviation_m: f64 },
    /// A surface or curve evaluation failed or overflowed.
    Eval,
    /// A loop of the face does not continue at the vertex (unreachable for a built body).
    BrokenLoop { face: TopologyId },
    /// [`cad_sign`] refused its inputs.
    Sign(SignError),
}

impl IncidError {
    /// The reason, when only this point has no answer.
    pub fn of_the_point(&self) -> Option<Unanswered> {
        match self {
            IncidError::Mapping { .. } => Some(Unanswered::EdgeOffFace),
            IncidError::Inversion { .. } => Some(Unanswered::Search),
            _ => None,
        }
    }

    /// Stable variant name.
    pub fn code(&self) -> &'static str {
        match self {
            IncidError::Pcurve(_) => "Pcurve",
            IncidError::BadPcurves => "BadPcurves",
            IncidError::NonFiniteHit => "NonFiniteHit",
            IncidError::UnknownFace { .. } => "UnknownFace",
            IncidError::NotOnFace { .. } => "NotOnFace",
            IncidError::Adjacency(_) => "Adjacency",
            IncidError::Inversion { .. } => "Inversion",
            IncidError::Mapping { .. } => "Mapping",
            IncidError::Eval => "Eval",
            IncidError::BrokenLoop { .. } => "BrokenLoop",
            IncidError::Sign(_) => "Sign",
        }
    }
}

impl fmt::Display for IncidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IncidError::Pcurve(e) => write!(f, "pcurves: {e}"),
            IncidError::BadPcurves => write!(f, "pcurves do not belong to the body"),
            IncidError::NonFiniteHit => write!(f, "hit has a non-finite or negative value"),
            IncidError::UnknownFace { face } => write!(f, "{face} is not a face of the body"),
            IncidError::NotOnFace { entity } => write!(f, "{entity} is not on the hit face"),
            IncidError::Adjacency(e) => write!(f, "adjacency: {e}"),
            IncidError::Inversion { face } => write!(f, "foot could not be inverted onto face {face}"),
            IncidError::Mapping { face, deviation_m } => {
                write!(f, "no parameters on face {face} reproduce the foot (deviation {deviation_m:e} m)")
            }
            IncidError::Eval => write!(f, "evaluation failed"),
            IncidError::BrokenLoop { face } => write!(f, "a loop of face {face} does not continue at the vertex"),
            IncidError::Sign(e) => write!(f, "cad_sign: {e}"),
        }
    }
}

impl std::error::Error for IncidError {}

impl From<AdjError> for IncidError {
    fn from(e: AdjError) -> Self {
        IncidError::Adjacency(e)
    }
}

/// Why [`Incid::incident_at`] gives no normals: the sign is not defined there (a flag, not
/// an error, REQ-004), or the computation failed.
#[derive(Debug, Clone, PartialEq)]
pub enum Undefined {
    /// The rule defines no sign at this foot: the reason and the entity that causes it.
    Sign { reason: SignUndefined, entity: TopologyId },
    /// The computation failed.
    Error(IncidError),
}

impl From<IncidError> for Undefined {
    fn from(e: IncidError) -> Self {
        Undefined::Error(e)
    }
}

impl From<AdjError> for Undefined {
    fn from(e: AdjError) -> Self {
        Undefined::Error(IncidError::Adjacency(e))
    }
}

// ---------------------------------------------------------------- small helpers

fn add3(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub3(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot3(a: V3, b: V3) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

fn cross3(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn scale3(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn finite3(a: V3) -> bool {
    a.iter().all(|x| x.is_finite())
}

/// `hypot(hypot(a0, a1), a2)`, `None` when not finite.
fn norm3(a: V3) -> Option<f64> {
    let h = fid_num::f::hypot(a[0], a[1]).ok()?;
    let n = fid_num::f::hypot(h, a[2]).ok()?;
    n.is_finite().then_some(n)
}

/// `a / |a|`, `None` for a zero or non-finite vector.
fn unit3(a: V3) -> Option<V3> {
    let n = norm3(a)?;
    if n > 0.0 {
        let u = [a[0] / n, a[1] / n, a[2] / n];
        finite3(u).then_some(u)
    } else {
        None
    }
}

/// `x` limited to `[lo, hi]` (no `f64::min`/`max`).
fn clamp(x: f64, lo: f64, hi: f64) -> f64 {
    if x < lo {
        lo
    } else if x > hi {
        hi
    } else {
        x
    }
}

fn magnitude(x: f64) -> f64 {
    let a = x.abs();
    if a > 1.0 {
        a
    } else {
        1.0
    }
}

/// Start and end vertex of a coedge in its own direction.
fn ends(co: &Coedge, e: &Edge) -> (VertexIx, VertexIx) {
    match co.sense() {
        Sense::Same => (e.start(), e.end()),
        Sense::Reversed => (e.end(), e.start()),
    }
}

/// Edge parameters at the start and end of a coedge.
fn coedge_params(co: &Coedge, e: &Edge) -> (f64, f64) {
    let [t0, t1] = e.param_range();
    match co.sense() {
        Sense::Same => (t0, t1),
        Sense::Reversed => (t1, t0),
    }
}

// ---------------------------------------------------------------- face surface

#[derive(Clone, Copy)]
enum Surf<'a> {
    Analytic(&'a AnalyticSurface),
    Nurbs(&'a NurbsSurface),
}

impl<'a> Surf<'a> {
    fn dynamic(&self) -> &'a dyn Surface {
        match *self {
            Surf::Analytic(s) => s,
            Surf::Nurbs(s) => s,
        }
    }

    /// Parameters moved into the evaluable domain: a sphere's latitude clamped to
    /// `[-pi/2, pi/2]`; a NURBS direction wrapped by its period when periodic, else clamped.
    /// Analytic periodic parameters are evaluated as given.
    fn prep(&self, uv: [f64; 2]) -> [f64; 2] {
        match *self {
            Surf::Analytic(AnalyticSurface::Sphere(_)) => [uv[0], clamp(uv[1], -FRAC_PI_2, FRAC_PI_2)],
            Surf::Analytic(_) => uv,
            Surf::Nurbs(n) => {
                let ((u0, u1), (v0, v1)) = n.domain();
                let fit = |x: f64, lo: f64, hi: f64, periodic: bool| -> f64 {
                    if (lo..=hi).contains(&x) {
                        // Both ends of a period stay as they are: the surface can have a corner there.
                        x
                    } else if periodic {
                        let w = hi - lo;
                        let y = x - w * ((x - lo) / w).floor();
                        clamp(y, lo, hi)
                    } else {
                        clamp(x, lo, hi)
                    }
                };
                [fit(uv[0], u0, u1, n.periodic_u()), fit(uv[1], v0, v1, n.periodic_v())]
            }
        }
    }

    /// Whether `uv` lies in a bounded direction's domain (fallback candidates only).
    fn in_domain(&self, uv: [f64; 2]) -> bool {
        match *self {
            Surf::Analytic(AnalyticSurface::Sphere(_)) => (-FRAC_PI_2..=FRAC_PI_2).contains(&uv[1]),
            Surf::Analytic(_) => true,
            Surf::Nurbs(n) => {
                let ((u0, u1), (v0, v1)) = n.domain();
                (n.periodic_u() || (u0..=u1).contains(&uv[0])) && (n.periodic_v() || (v0..=v1).contains(&uv[1]))
            }
        }
    }

    fn point(&self, uv: [f64; 2]) -> Result<V3, IncidError> {
        let uv = self.prep(uv);
        let p = self.dynamic().eval(uv[0], uv[1], 0).map_err(|_| IncidError::Eval)?.p;
        if finite3(p) {
            Ok(p)
        } else {
            Err(IncidError::Eval)
        }
    }

    /// `(S, Su, Sv)` at `uv`.
    fn first(&self, uv: [f64; 2]) -> Result<[V3; 3], IncidError> {
        let uv = self.prep(uv);
        let d = self.dynamic().eval(uv[0], uv[1], 1).map_err(|_| IncidError::Eval)?;
        match (d.su, d.sv) {
            (Some(su), Some(sv)) if finite3(su) && finite3(sv) => Ok([d.p, su, sv]),
            _ => Err(IncidError::Eval),
        }
    }

    /// Unit surface normal, `None` where degenerate.
    fn normal(&self, uv: [f64; 2]) -> Result<Option<V3>, IncidError> {
        let uv = self.prep(uv);
        let n = self.dynamic().normal(uv[0], uv[1]).map_err(|_| IncidError::Eval)?;
        Ok(n.filter(|n| finite3(*n)))
    }

    /// Certified surface parameters of a point on (or next to) the surface.
    fn invert(&self, q: V3, face: &TopologyId) -> Result<[f64; 2], IncidError> {
        let fail = || IncidError::Inversion { face: face.clone() };
        match *self {
            Surf::Analytic(s) => s.invert(q).map(|f| [f.u, f.v]).map_err(|_| fail()),
            // GEO.NURBS.INVERT returns `Ok` only for a certified answer (fail closed).
            Surf::Nurbs(s) => invert_surface(s, q).map(|i| [i.u, i.v]).map_err(|_| fail()),
        }
    }
}

// ---------------------------------------------------------------- the prepared body

/// A body prepared for incident-normal and sign queries: its adjacency index and its
/// pcurves (GEO.CAD.TOPO.ADJ, GEO.CAD.TOPO.PCURVE).
#[derive(Debug, Clone)]
pub struct Incid<'b> {
    adj: Adjacency<'b>,
    pcurves: Pcurves,
    gap_limit_m: f64,
    /// Per face, of a cone where it has normals ([`normals_of`]).
    cones: Vec<Option<ConeNormals>>,
    loose: OnceLock<LooseEdges>,
}

/// The edges that lie off a face by more than [`DEFAULT_TOL_M`], and the knives.
#[derive(Debug, Clone, Default)]
struct LooseEdges {
    of_face: Vec<Vec<Loose>>,
    /// The vertices of every face where faces can cross, and how far from there.
    corners: Vec<Vec<(VertexIx, f64)>>,
    /// Per face its edges that are a knife somewhere.
    knives: Vec<Vec<EdgeIx>>,
    largest: f64,
}

#[derive(Debug, Clone, Copy)]
struct Loose {
    edge: EdgeIx,
    /// How far it lies off a face at most.
    gap: f64,
    /// How far from the edge the faces may cross, when they meet at a sharp angle.
    crossing: Option<f64>,
}

/// What the walls around a foot say of it.
enum Wall {
    /// The foot lies outside (or inside) the material, because a wall there cuts its face off.
    Crossed { outside: bool, around: Around },
    /// That cannot be told.
    Unclear,
}

/// What [`Incid::judged`] says of a point.
struct Judged {
    list: Vec<Incident>,
    /// The faces of the list tell the side.
    clear: bool,
    /// The point is nearer than the gap of an edge there.
    near: bool,
    /// Beside a knife the side, outside or not.
    told: Option<bool>,
    /// The point is ahead of the knife: no normal of the list is the outward direction.
    ahead: bool,
    /// How far something lies off its place there.
    gap: f64,
}

fn largest_gap_of(list: &[Incident]) -> f64 {
    list.iter().fold(0.0, |g, i| if i.gap_m > g { i.gap_m } else { g })
}

/// A face's outward normal and whether the fallback gave it.
type Outward = Option<(V3, bool)>;

impl<'b> Incid<'b> {
    /// Builds the adjacency of `body` and derives its pcurves at [`DEFAULT_TOL_M`]. A coedge
    /// whose pcurve cannot be derived is not an error here: its face parameters come from
    /// inverting the foot onto the face surface instead.
    pub fn new(body: &'b Body) -> Result<Incid<'b>, IncidError> {
        let pcurves = derive_pcurves(body, DEFAULT_TOL_M).map_err(IncidError::Pcurve)?;
        Incid::from_parts(Adjacency::build(body), pcurves)
    }

    /// From an adjacency index and the pcurves of the same body (shared with
    /// GEO.DIST.FACE.ONE); [`IncidError::BadPcurves`] when the counts do not match the body.
    pub fn from_parts(adj: Adjacency<'b>, pcurves: Pcurves) -> Result<Incid<'b>, IncidError> {
        let body = adj.body();
        if pcurves.curves.len() != body.coedges().len() || pcurves.charts.len() != body.faces().len() {
            return Err(IncidError::BadPcurves);
        }
        let mut size = 0.0;
        if let Some(first) = body.vertices().first().map(|v| v.point()) {
            let (mut lo, mut hi) = (first, first);
            for p in body.vertices().iter().map(|v| v.point()) {
                for k in 0..3 {
                    lo[k] = if p[k] < lo[k] { p[k] } else { lo[k] };
                    hi[k] = if p[k] > hi[k] { p[k] } else { hi[k] };
                }
            }
            size = norm3(sub3(hi, lo)).filter(|x| x.is_finite()).unwrap_or(0.0);
        }
        let limit = GAP_REL * size;
        let gap_limit_m = if limit > MAP_TOL_M { limit } else { MAP_TOL_M };
        let cone = |face: &Face| {
            let Some(AnalyticSurface::Cone(c)) = face.surface().as_analytic() else { return None };
            let Some(EntityIx::Face(f)) = body.lookup(face.id()) else { return None };
            let trim = TrimIndex::build(body, &pcurves, f).ok()?;
            normals_of(&trim, c.radius(), c.half_angle())
        };
        let cones = body.faces().iter().map(cone).collect();
        Ok(Incid { adj, pcurves, gap_limit_m, cones, loose: OnceLock::new() })
    }

    /// How far an edge may lie off its face here (module docs, [`GAP_REL`]).
    pub fn gap_limit_m(&self) -> f64 {
        self.gap_limit_m
    }

    /// The largest distance of an edge from a face that it bounds, at five places of each edge, and that edge.
    /// Larger than [`Incid::gap_limit_m`] means that points there have no answer. An edge without a 3-D
    /// curve, or whose place on the face is not found, is left out.
    pub fn largest_gap(&self) -> Option<(f64, TopologyId)> {
        let body = self.body();
        let mut most: Option<(f64, TopologyId)> = None;
        for edge in body.edges() {
            let Some(curve) = edge.curve() else { continue };
            let [t0, t1] = edge.param_range();
            for cid in self.adj.coedges_of_edge(edge.id()).unwrap_or_default() {
                let Ok(c) = self.coedge_ix(&cid) else { continue };
                for k in 0..5 {
                    let t = t0 + (t1 - t0) * (f64::from(k) / 4.0);
                    let gap = match curve_point(curve, t).map(|p| self.uv_on(c, Some(t), p)) {
                        Some(Ok((_, gap))) => gap,
                        Some(Err(IncidError::Mapping { deviation_m, .. })) => deviation_m,
                        _ => continue,
                    };
                    if most.as_ref().is_none_or(|(m, _)| gap > *m) {
                        most = Some((gap, edge.id().clone()));
                    }
                }
            }
        }
        most
    }

    /// The body.
    pub fn body(&self) -> &'b Body {
        self.adj.body()
    }

    /// The adjacency index.
    pub fn adjacency(&self) -> &Adjacency<'b> {
        &self.adj
    }

    /// The pcurves.
    pub fn pcurves(&self) -> &Pcurves {
        &self.pcurves
    }

    /// The signed distance of `p` for its closest point `hit` (module docs): [`cad_sign`] with
    /// the incident normals ([`Incid::incident_from`]) and [`FOOT_ERROR_M`]. Where an edge lies off its faces and
    /// the side cannot be told the status is [`SignStatus::Undecidable`]. Where the sign is not defined (REQ-004) the
    /// result has status [`SignStatus::Undefined`] and the unsigned distance; that is not an
    /// error.
    pub fn signed(&self, p: [f64; 3], hit: &FaceHit) -> Result<Signed, IncidError> {
        self.signed_among(p, hit, &|_| true)
    }

    /// [`Incid::signed`] for a closest point among those faces of the body that `held` names: inside one of them
    /// the side is that face's own beside a knife whose other face is not held, and where only a wall that is not
    /// held crosses it.
    pub fn signed_among(
        &self,
        p: [f64; 3],
        hit: &FaceHit,
        held: &dyn Fn(FaceIx) -> bool,
    ) -> Result<Signed, IncidError> {
        match self.judged(p, hit, held) {
            Ok(Judged { list, clear, near, told, .. }) => {
                // With `told` only the distance and its bound are asked for: they do not depend on the normals.
                let pairs: Vec<(V3, f64)> = match told {
                    Some(_) => vec![([0.0, 0.0, 1.0], PI)],
                    None => list.iter().map(|i| (i.normal, i.angle)).collect(),
                };
                let mut s = cad_sign(p, hit.foot, FOOT_ERROR_M, &pairs).map_err(IncidError::Sign)?;
                let gap = largest_gap_of(&list);
                if gap > DEFAULT_TOL_M {
                    s.bound += gap;
                }
                if let (Some(outside), false) = (told, s.status == SignStatus::OnSurface) {
                    let (status, distance) = match outside {
                        true => (SignStatus::Outside, s.unsigned),
                        false => (SignStatus::Inside, 0.0 - s.unsigned),
                    };
                    s = Signed { distance, status, ..s };
                }
                if (near || !clear) && matches!(s.status, SignStatus::Inside | SignStatus::Outside) {
                    s = Signed { distance: s.unsigned, status: SignStatus::Undecidable, ..s };
                }
                Ok(s)
            }
            Err(Undefined::Error(e)) => Err(e),
            Err(Undefined::Sign { reason, .. }) => {
                // The distance and its bound do not depend on the normals: take them from the
                // same rule with a placeholder normal, then withhold the sign.
                let s = cad_sign(p, hit.foot, FOOT_ERROR_M, &[([0.0, 0.0, 1.0], PI)]).map_err(IncidError::Sign)?;
                Ok(Signed {
                    distance: s.unsigned,
                    unsigned: s.unsigned,
                    status: SignStatus::Undefined(reason),
                    bound: s.bound,
                })
            }
        }
    }

    /// The faces incident at the foot of `hit`, their outward normals and angles, in the
    /// order of REQ-002 and REQ-003 (module docs), or why there are none.
    pub fn incident_at(&self, hit: &FaceHit) -> Result<Vec<Incident>, Undefined> {
        self.around(hit).map(|a| a.list)
    }

    /// What tells the side of `p`, whose closest point is `hit`: the faces of [`Incid::incident_at`], or the one of
    /// them that `p` lies over when the edge or vertex at the foot lies off its faces, or beside a knife the side
    /// itself (module docs). [`IncidError::Mapping`] where they do not tell it.
    pub fn incident_from(&self, p: [f64; 3], hit: &FaceHit) -> Result<FootSide, Undefined> {
        self.incident_among(p, hit, &|_| true)
    }

    /// [`Incid::incident_from`] for a closest point among the faces that `held` names, as [`Incid::signed_among`].
    pub fn incident_among(
        &self,
        p: [f64; 3],
        hit: &FaceHit,
        held: &dyn Fn(FaceIx) -> bool,
    ) -> Result<FootSide, Undefined> {
        let Judged { list, clear, told, ahead, gap, .. } = self.judged(p, hit, held)?;
        if clear {
            return Ok(match told {
                Some(outside) if ahead => FootSide::Known { outside, faces: list },
                _ => FootSide::Normals(list),
            });
        }
        if gap <= DEFAULT_TOL_M {
            let entity = match &hit.feature {
                FaceFeature::Interior => hit.face.clone(),
                FaceFeature::Edge(id) | FaceFeature::Vertex(id) => id.clone(),
            };
            return Err(Undefined::Sign { reason: SignUndefined::Degenerate, entity });
        }
        Err(IncidError::Mapping { face: hit.face.clone(), deviation_m: gap }.into())
    }

    /// The faces that tell the side of `p`, and whether they do.
    fn judged(&self, p: V3, hit: &FaceHit, held: &dyn Fn(FaceIx) -> bool) -> Result<Judged, Undefined> {
        let own = self.around(hit)?;
        let (around, inside) = match self.beside_a_knife(hit, held)? {
            Some(knife) => (knife, own.list.first().copied()),
            None => (own, None),
        };
        let own_gap = around.gap();
        let told = match around.judge(p, hit.foot) {
            Judge::Told(outside) => Some(outside),
            _ => None,
        };
        let mut ahead = false;
        let (mut list, clear, wall) = match told {
            Some(outside) => {
                // Over one of the faces its normal is the direction, as anywhere else.
                let over = match inside {
                    Some(own) => self.over_from_inside(sub3(p, hit.foot), hit, own, &around, outside),
                    None => around.nearest(p, hit.foot, outside, true).and_then(|k| around.list.get(k).copied()),
                };
                ahead = over.is_none();
                (over.map_or(around.list, |i| vec![i]), true, 0.0)
            }
            None => self.telling(p, hit, around, held)?,
        };
        let clear = clear && (told.is_some() || !side::cancel(&list, CANCELS));
        let near = self.gap_beyond(hit, own_gap)?;
        if let Some(gap) = near {
            list.iter_mut().for_each(|i| i.gap_m = 2.0 * gap);
        }
        let gap = [own_gap, wall].into_iter().fold(largest_gap_of(&list), |g, x| if x > g { x } else { g });
        Ok(Judged { list, clear, near: near.is_some(), told, ahead, gap })
    }

    /// The face that `v` leads away from at a foot inside a face beside a knife: that face, or the other one, which
    /// is as near, when it is on the other side of the material.
    fn over_from_inside(&self, v: V3, hit: &FaceHit, own: Incident, a: &Around, outside: bool) -> Option<Incident> {
        let agrees = |i: &Incident| if outside { dot3(v, i.normal) > 0.0 } else { dot3(v, i.normal) < 0.0 };
        if agrees(&own) {
            return Some(own);
        }
        let k = a.clearest(v, outside)?;
        let (at_edge, f) = (*a.list.get(k)?, *a.faces.get(k)?);
        let here = || {
            let (surf, _, id) = self.surface(f).ok()?;
            let (uv, _) = self.inversion(&surf, id, hit.foot).ok()?;
            Some(self.outward(f, uv).ok()??.0)
        };
        let there = here().map_or(at_edge, |normal| Incident { normal, ..at_edge });
        Some(if agrees(&there) { there } else { at_edge })
    }

    /// What lies around the knife that a foot inside a face is beside, within the first step from it. The other face
    /// is as near there, and which of the two has the foot does not tell the side. With the other face not `held` the
    /// foot is the closest point of this face alone, whose normal does.
    fn beside_a_knife(&self, hit: &FaceHit, held: &dyn Fn(FaceIx) -> bool) -> Result<Option<Around>, Undefined> {
        let f = self.face_ix(&hit.face)?;
        if !matches!(hit.feature, FaceFeature::Interior) {
            return Ok(None);
        }
        for &e in self.loose_edges().knives.get(f.index()).into_iter().flatten() {
            if let Some((id, at, t)) = self.place_on(e, KNIFE_STEP * DEFAULT_TOL_M, hit.foot)? {
                let around = self.at_edge(f, id, at, Some(t), self.gap_limit_m)?;
                if around.has_knife() && around.faces.iter().all(|&f| held(f)) {
                    return Ok(Some(around));
                }
            }
        }
        Ok(None)
    }

    /// The largest gap at or beside the foot that is not less than the distance. An edge farther off than any
    /// may be counts with the limit: it says nothing of the inside of a face farther away.
    fn gap_beyond(&self, hit: &FaceHit, own: f64) -> Result<Option<f64>, IncidError> {
        let loose = self.loose_edges();
        let mut most = if own > DEFAULT_TOL_M && own >= hit.distance { Some(own) } else { None };
        if hit.distance > loose.largest {
            return Ok(most);
        }
        let faces = match &hit.feature {
            FaceFeature::Interior => vec![hit.face.clone()],
            FaceFeature::Edge(id) => self.adj.faces_of_edge(id)?,
            FaceFeature::Vertex(id) => self.adj.faces_of_vertex(id)?,
        };
        for id in &faces {
            for e in loose.of_face.get(self.face_ix(id)?.index()).into_iter().flatten() {
                let gap = if e.gap > self.gap_limit_m { self.gap_limit_m } else { e.gap };
                if gap >= hit.distance
                    && most.is_none_or(|m| gap > m)
                    && self.place_on(e.edge, SHARP_REACH * gap, hit.foot)?.is_some()
                {
                    most = Some(gap);
                }
            }
        }
        Ok(most)
    }

    /// The faces that tell the side of `p` among those around its foot, and whether they do. The last is the gap of
    /// the walls when it is them that keep it open.
    fn telling(
        &self,
        p: V3,
        hit: &FaceHit,
        a: Around,
        held: &dyn Fn(FaceIx) -> bool,
    ) -> Result<(Vec<Incident>, bool, f64), Undefined> {
        let one = |a: &Around, k: usize| a.list.get(k).copied().into_iter().collect::<Vec<_>>();
        let v = sub3(p, hit.foot);
        let (list, clear) = if matches!(hit.feature, FaceFeature::Interior) && a.list.len() == 1 {
            (a.list.clone(), true)
        } else {
            match a.judge(p, hit.foot) {
                Judge::All => (a.list.clone(), true),
                Judge::One(k) => (one(&a, k), true),
                Judge::Unclear | Judge::Told(_) => (a.list.clone(), false),
            }
        };
        let side = side::weighted(&list, v);
        if !clear || side == 0.0 {
            return Ok((list, clear, 0.0));
        }
        match self.wall(hit.foot, &a.faces, a.gap(), held)? {
            None => Ok((list, true, 0.0)),
            Some(Wall::Unclear) => Ok((list, false, self.loose_edges().largest)),
            Some(Wall::Crossed { outside, .. }) if outside == (side > 0.0) => Ok((list, true, 0.0)),
            Some(Wall::Crossed { outside, around }) => {
                let face = self.face_ix(&hit.face)?;
                self.within(face, around.gap(), self.gap_limit_m)?;
                let told = around.clearest(v, outside).map(|k| one(&around, k));
                let clear = told.is_some();
                let mut list = told.unwrap_or(around.list.clone());
                list.iter_mut().for_each(|i| i.gap_m = around.gap());
                Ok((list, clear, around.gap()))
            }
        }
    }

    /// Whether another wall cuts the faces `own` off at `foot`, a place on all of them (module docs). A wall that is
    /// not `held` does not.
    fn wall(
        &self,
        foot: V3,
        own: &[FaceIx],
        own_gap: f64,
        held: &dyn Fn(FaceIx) -> bool,
    ) -> Result<Option<Wall>, Undefined> {
        let loose = self.loose_edges();
        // Whether there are other faces, and none of them is held.
        let alone = |ids: Vec<TopologyId>| -> Result<bool, IncidError> {
            let mut missing = false;
            for id in &ids {
                let f = self.face_ix(id)?;
                if !own.contains(&f) {
                    if held(f) {
                        return Ok(false);
                    }
                    missing = true;
                }
            }
            Ok(missing)
        };
        let mut unclear = false;
        for &f in own {
            for e in loose.of_face.get(f.index()).into_iter().flatten() {
                let Some(reach) = e.crossing else { continue };
                let Some((id, at, t)) = self.place_on(e.edge, reach, foot)? else { continue };
                if alone(self.adj.faces_of_edge(id)?)? {
                    continue;
                }
                match self.at_edge(f, id, at, Some(t), f64::INFINITY) {
                    Ok(around) => match self.cut_off(foot, own, own_gap, around, held)? {
                        Some(Wall::Unclear) => unclear = true,
                        Some(w) => return Ok(Some(w)),
                        None => {}
                    },
                    Err(_) => unclear = true,
                }
            }
            for &(v, reach) in loose.corners.get(f.index()).into_iter().flatten() {
                if norm3(sub3(foot, self.vertex_point(v)?)).is_none_or(|d| d > reach) {
                    continue;
                }
                let (id, face) = (self.vertex_id(v)?, self.surface(f)?.2);
                if alone(self.adj.faces_of_vertex(id)?)? {
                    continue;
                }
                match self.at_vertex(face, id) {
                    Ok(around) => match self.cut_off(foot, own, own_gap, around, held)? {
                        Some(Wall::Unclear) => unclear = true,
                        Some(w) => return Ok(Some(w)),
                        None => {}
                    },
                    Err(_) => unclear = true,
                }
            }
        }
        Ok(unclear.then_some(Wall::Unclear))
    }

    /// [`Incid::wall`] for the faces around one edge or vertex.
    fn cut_off(
        &self,
        foot: V3,
        own: &[FaceIx],
        own_gap: f64,
        around: Around,
        held: &dyn Fn(FaceIx) -> bool,
    ) -> Result<Option<Wall>, IncidError> {
        // Walls that cross because of the gaps alone do not reach farther behind each other than that.
        let deep = around.list.iter().fold(own_gap, |s, i| s + i.gap_m) * 2.0;
        let sure = FOOT_ERROR_M + own_gap;
        let normal_of = |f: FaceIx| around.faces.iter().position(|g| *g == f).and_then(|k| around.list.get(k));
        let mut unclear = false;
        for (&f, far) in around.faces.iter().zip(&around.list) {
            if own.contains(&f)
                || !held(f)
                || !own.iter().filter_map(|o| normal_of(*o)).any(|n| dot3(n.normal, far.normal) < 0.0)
            {
                continue;
            }
            let (surf, _, id) = self.surface(f)?;
            let (uv, _) = self.inversion(&surf, id, foot)?;
            let Some((n, _)) = self.outward(f, uv)? else { continue };
            let s = dot3(sub3(foot, surf.point(uv)?), n);
            if s.abs() > deep {
                continue;
            }
            match around.cuts(s > 0.0) {
                Some(false) => {}
                Some(true) if s.abs() > sure => return Ok(Some(Wall::Crossed { outside: s > 0.0, around })),
                _ if s.abs() > FOOT_ERROR_M => unclear = true,
                _ => {}
            }
        }
        Ok(unclear.then_some(Wall::Unclear))
    }

    fn loose_edges(&self) -> &LooseEdges {
        self.loose.get_or_init(|| {
            let faces = self.body().faces().len();
            let mut all = LooseEdges {
                of_face: vec![Vec::new(); faces],
                corners: vec![Vec::new(); faces],
                knives: vec![Vec::new(); faces],
                largest: 0.0,
            };
            let mut ends: Vec<(VertexIx, f64)> = Vec::new();
            for edge in self.body().edges() {
                let Some((loose, knife, faces)) = self.looseness(edge) else { continue };
                for f in faces.iter().filter(|_| knife) {
                    if let Some(list) = all.knives.get_mut(f.index()) {
                        list.push(loose.edge);
                    }
                }
                if loose.gap <= DEFAULT_TOL_M {
                    continue;
                }
                all.largest = if loose.gap > all.largest { loose.gap } else { all.largest };
                for f in faces {
                    if let Some(list) = all.of_face.get_mut(f.index()) {
                        list.push(loose);
                    }
                }
                for v in [edge.start(), edge.end()] {
                    match ends.iter_mut().find(|x| x.0 == v) {
                        Some(x) if x.1 >= loose.gap => {}
                        Some(x) => x.1 = loose.gap,
                        None => ends.push((v, loose.gap)),
                    }
                }
            }
            for (v, gap) in ends {
                for (f, reach) in self.pointed(v, gap).into_iter().flatten() {
                    if let Some(list) = all.corners.get_mut(f.index()) {
                        list.push((v, reach));
                    }
                }
            }
            all
        })
    }

    /// The faces that meet at vertex `v` and how far from there they can cross, `gap` the largest of its edges;
    /// `None` when no two of them face away from each other.
    fn pointed(&self, v: VertexIx, gap: f64) -> Option<Vec<(FaceIx, f64)>> {
        let id = self.vertex_id(v).ok()?;
        let around = self.at_vertex(self.adj.faces_of_vertex(id).ok()?.first()?, id).ok()?;
        let mut least: Option<f64> = None;
        for (k, a) in around.list.iter().enumerate() {
            for b in around.list.iter().skip(k + 1).filter(|b| dot3(a.normal, b.normal) < 0.0) {
                let s = norm3(cross3(a.normal, b.normal))?;
                least = if least.is_some_and(|l| l <= s) { least } else { Some(s) };
            }
        }
        let reach = CROSS_REACH * gap / least.map(|s| if s > 1e-3 { s } else { 1e-3 })?;
        Some(around.faces.iter().map(|f| (*f, reach)).collect())
    }

    /// How far `edge` lies off its two faces (module docs), and whether they are a knife somewhere; `None` within
    /// [`DEFAULT_TOL_M`] and where the faces are no sharp edge.
    fn looseness(&self, edge: &Edge) -> Option<(Loose, bool, [FaceIx; 2])> {
        let curve = edge.curve()?;
        let Some(EntityIx::Edge(ix)) = self.body().lookup(edge.id()) else { return None };
        let uses = self.two_uses(edge.id()).ok()?;
        let [(_, a), (_, b)] = uses.as_slice() else { return None };
        let [t0, t1] = edge.param_range();
        // The gap, and the sine of the angle between the faces where it is sharp.
        let at = |k: u32, of: u32| -> Option<(f64, Option<f64>)> {
            let t = t0 + (t1 - t0) * (f64::from(k) / f64::from(of - 1));
            let p = curve_point(curve, t)?;
            let (mut gap, mut normals) = (0.0, [None; 2]);
            for (c, n) in [*a, *b].into_iter().zip(&mut normals) {
                let (uv, g) = self.nearest_uv(c, Some(t), p).ok()?;
                gap = if g > gap { g } else { gap };
                *n = self.outward(self.coedge(c).ok()?.2, uv).ok().flatten().map(|n| n.0);
            }
            let sine = match normals {
                [Some(m), Some(n)] if dot3(m, n) < 0.0 => norm3(cross3(m, n)),
                _ => None,
            };
            Some((gap, sine))
        };
        // Most edges lie on their faces: a few places tell.
        if !(0..5).filter_map(|k| at(k, 5)).any(|(gap, sine)| gap > DEFAULT_TOL_M || sine.is_some()) {
            return None;
        }
        let (mut gap, mut least) = (0.0, None);
        for (g, sine) in (0..SHARP_PLACES).filter_map(|k| at(k, SHARP_PLACES)) {
            gap = if g > gap { g } else { gap };
            least = match (sine, least) {
                (Some(s), Some(l)) if s >= l => least,
                (Some(s), _) => Some(s),
                (None, _) => least,
            };
        }
        let crossing = least.map(|s| CROSS_REACH * gap / if s > 1e-3 { s } else { 1e-3 });
        let faces = [self.coedge(*a).ok()?.2, self.coedge(*b).ok()?.2];
        Some((Loose { edge: ix, gap, crossing }, least.is_some_and(|s| s <= side::FLAT), faces))
    }

    /// The place of the edge nearest to `foot`, when that is within `reach`.
    fn place_on(&self, e: EdgeIx, reach: f64, foot: V3) -> Result<Option<(&'b TopologyId, V3, f64)>, IncidError> {
        let edge = self.body().edge(e).ok_or(IncidError::Eval)?;
        let Some(curve) = edge.curve() else { return Ok(None) };
        let [t0, t1] = edge.param_range();
        let t = if let Some(a) = curve.as_analytic() {
            let Ok(f) = a.invert(foot) else { return Ok(None) };
            let (lo, hi) = a.domain();
            if (hi - lo).is_finite() {
                into_range(f.t, hi - lo, t0, t1)
            } else {
                f.t
            }
        } else {
            let n = curve.as_nurbs().ok_or(IncidError::Eval)?;
            if !near_box(n.ctrl(), foot, reach) {
                return Ok(None);
            }
            match invert_curve(n, foot) {
                Ok(i) => i.t,
                Err(_) => return Ok(None),
            }
        };
        let t = clamp(t, t0, t1);
        let at = curve_point(curve, t).ok_or(IncidError::Eval)?;
        let d = norm3(sub3(at, foot)).ok_or(IncidError::Eval)?;
        Ok((d <= reach).then(|| (edge.id(), at, t)))
    }

    fn around(&self, hit: &FaceHit) -> Result<Around, Undefined> {
        if !(finite3(hit.foot) && hit.uv.iter().all(|x| x.is_finite()) && hit.distance.is_finite())
            || hit.distance < 0.0
        {
            return Err(IncidError::NonFiniteHit.into());
        }
        let face = self.face_ix(&hit.face)?;
        match &hit.feature {
            FaceFeature::Interior => self.interior(face, &hit.face, hit),
            FaceFeature::Edge(id) => match self.at_its_corner(id, hit.foot) {
                Some(vertex) => self.at_corner(&hit.face, vertex, hit.foot),
                None => self.at_edge(face, id, hit.foot, None, self.gap_limit_m),
            },
            FaceFeature::Vertex(id) => self.at_corner(&hit.face, id, hit.foot),
        }
    }

    // ------------------------------------------------------------ lookups

    fn face_ix(&self, id: &TopologyId) -> Result<FaceIx, IncidError> {
        match self.body().lookup(id) {
            Some(EntityIx::Face(f)) => Ok(f),
            _ => Err(IncidError::UnknownFace { face: id.clone() }),
        }
    }

    fn coedge_ix(&self, id: &TopologyId) -> Result<CoedgeIx, IncidError> {
        match self.body().lookup(id) {
            Some(EntityIx::Coedge(c)) => Ok(c),
            _ => Err(IncidError::Eval),
        }
    }

    /// The coedge, its edge and its face.
    fn coedge(&self, c: CoedgeIx) -> Result<(&'b Coedge, &'b Edge, FaceIx), IncidError> {
        let body = self.body();
        let co = body.coedge(c).ok_or(IncidError::Eval)?;
        let e = body.edge(co.edge()).ok_or(IncidError::Eval)?;
        let f = body.r#loop(co.r#loop()).ok_or(IncidError::Eval)?.face();
        Ok((co, e, f))
    }

    fn surface(&self, f: FaceIx) -> Result<(Surf<'b>, Sense, &'b TopologyId), IncidError> {
        let face = self.body().face(f).ok_or(IncidError::Eval)?;
        let s = match (face.surface().as_analytic(), face.surface().as_nurbs()) {
            (Some(a), _) => Surf::Analytic(a),
            (None, Some(n)) => Surf::Nurbs(n),
            (None, None) => return Err(IncidError::Eval),
        };
        Ok((s, face.sense(), face.id()))
    }

    fn vertex_id(&self, v: VertexIx) -> Result<&'b TopologyId, IncidError> {
        self.body().vertex(v).map(|x| x.id()).ok_or(IncidError::Eval)
    }

    fn vertex_point(&self, v: VertexIx) -> Result<V3, IncidError> {
        self.body().vertex(v).map(|x| x.point()).ok_or(IncidError::Eval)
    }

    // ------------------------------------------------------------ trim curves

    /// The coedge's trim curve at edge parameter `t`: `uv` and `duv/dt` (when defined), or
    /// `None` when the coedge has no usable trim curve.
    fn trim_at(&self, c: CoedgeIx, t: f64) -> Option<([f64; 2], Option<[f64; 2]>)> {
        match self.pcurves.curves.get(c.index())? {
            Ok(TrimCurve::Imported(curve)) => {
                if let Some((o, d)) = curve.as_line() {
                    let uv = [o[0] + t * d[0], o[1] + t * d[1]];
                    return Some((uv, Some(d)));
                }
                let n = curve.as_nurbs()?;
                let e = n.eval(t, 1).ok()?;
                let d = e.d1.map(|d| [d[0], d[1]]);
                Some(([e.p[0], e.p[1]], d))
            }
            Ok(TrimCurve::Derived { uv, t: ts, .. }) => interpolate(uv, ts, t),
            Err(_) => None,
        }
    }

    /// Whether coedge `c` is a pole coedge (module docs).
    fn is_pole(&self, c: CoedgeIx) -> Result<bool, IncidError> {
        let (_, e, f) = self.coedge(c)?;
        if e.curve().is_some() || e.start() != e.end() {
            return Ok(false);
        }
        let (surf, _, _) = self.surface(f)?;
        let at = self.vertex_point(e.start())?;
        let [t0, t1] = e.param_range();
        for k in 0..POLE_SAMPLES {
            let t = if k + 1 == POLE_SAMPLES { t1 } else { t0 + ((t1 - t0) * k as f64) / (POLE_SAMPLES - 1) as f64 };
            let Some((uv, _)) = self.trim_at(c, t) else { return Ok(false) };
            let d = norm3(sub3(surf.point(uv)?, at)).ok_or(IncidError::Eval)?;
            if d > DEFAULT_TOL_M {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The parameter of `foot` on edge `e`, brought into the edge range; `None` when the edge
    /// has no 3-D curve or its curve does not pass within [`MAP_TOL_M`] of the foot.
    fn edge_param(&self, e: &Edge, foot: V3) -> Option<f64> {
        let curve = e.curve()?;
        let [t0, t1] = e.param_range();
        let (t, d) = if let Some(a) = curve.as_analytic() {
            let f = a.invert(foot).ok()?;
            let (lo, hi) = a.domain();
            let periodic = (hi - lo).is_finite();
            let t = if periodic { into_range(f.t, hi - lo, t0, t1) } else { f.t };
            (t, f.distance)
        } else {
            // GEO.NURBS.INVERT: `Ok` only for a certified answer (fail closed); a tie at the
            // joint of a closed curve gives the same point.
            let i = invert_curve(curve.as_nurbs()?, foot).ok()?;
            (i.t, i.distance)
        };
        (d <= MAP_TOL_M).then_some(clamp(t, t0, t1))
    }

    /// Verified parameters of `point` on the face of coedge `c`: the trim curve at `t` when
    /// given, else (or when that misses) the certified inversion (module docs).
    /// With them how far their point is from `point`.
    fn uv_on(&self, c: CoedgeIx, t: Option<f64>, point: V3) -> Result<([f64; 2], f64), IncidError> {
        let (uv, dev) = self.nearest_uv(c, t, point)?;
        self.within(self.coedge(c)?.2, dev, self.gap_limit_m)?;
        Ok((uv, dev))
    }

    /// [`Incid::uv_on`] however far that place is.
    fn nearest_uv(&self, c: CoedgeIx, t: Option<f64>, point: V3) -> Result<([f64; 2], f64), IncidError> {
        let (_, _, f) = self.coedge(c)?;
        let (surf, _, id) = self.surface(f)?;
        if let Some((uv, _)) = t.and_then(|t| self.trim_at(c, t)) {
            let dev = deviation(&surf, uv, point)?;
            if dev <= MAP_TOL_M {
                return self.at_own_end(c, t, point, (uv, dev));
            }
        }
        let found = self.inversion(&surf, id, point)?;
        self.at_own_end(c, t, point, found)
    }

    /// `found` or [`Incid::own_end`] of it, with the distance from there to `point`.
    fn at_own_end(
        &self,
        c: CoedgeIx,
        t: Option<f64>,
        point: V3,
        found: ([f64; 2], f64),
    ) -> Result<([f64; 2], f64), IncidError> {
        match self.own_end(c, t, point, found.0) {
            Some(uv) if uv != found.0 => Ok((uv, deviation(&self.surface(self.coedge(c)?.2)?.0, uv, point)?)),
            _ => Ok(found),
        }
    }

    fn inversion(&self, surf: &Surf<'_>, id: &TopologyId, point: V3) -> Result<([f64; 2], f64), IncidError> {
        let uv = surf.invert(point, id)?;
        Ok((uv, deviation(surf, uv, point)?))
    }

    fn within(&self, f: FaceIx, deviation_m: f64, limit: f64) -> Result<(), IncidError> {
        if deviation_m <= limit {
            return Ok(());
        }
        Err(IncidError::Mapping { face: self.surface(f)?.2.clone(), deviation_m })
    }

    // ------------------------------------------------------------ normals

    /// The outward normal of face `f` at `uv`, or by the ring rule near a singular point
    /// (module docs); `None` when the normal is degenerate there.
    fn outward(&self, f: FaceIx, uv: [f64; 2]) -> Result<Outward, IncidError> {
        let (surf, sense, _) = self.surface(f)?;
        // Past the apex of a cone the normal of the surface is that of the other nappe.
        match self.cones.get(f.index()).copied().flatten() {
            Some(ConeNormals::On(apex, side)) if (uv[1] - apex) * side < 0.0 => return Ok(None),
            Some(ConeNormals::Neither) => return Ok(None),
            _ => {}
        }
        let orient = |n: V3| match sense {
            Sense::Same => n,
            Sense::Reversed => [-n[0], -n[1], -n[2]],
        };
        let [_, su, sv] = surf.first(uv)?;
        let (lu, lv) = self.scales(f, &surf)?;
        let area = norm3(cross3(su, sv)).ok_or(IncidError::Eval)?;
        if area > NEAR_REL * (lu * lv) {
            if let Some(n) = surf.normal(uv)? {
                return Ok(Some((orient(n), false)));
            }
        }
        // Near a singular point: which direction collapses.
        let nu = norm3(su).ok_or(IncidError::Eval)? / lu;
        let nv = norm3(sv).ok_or(IncidError::Eval)? / lv;
        let r = if nu <= nv { 0 } else { 1 };
        let small = if r == 0 { nu } else { nv };
        if small.is_nan() || small > NEAR_SQRT {
            return Ok(None);
        }
        let o = 1 - r;
        let ((u0, u1), (v0, v1)) = surf.dynamic().domain();
        let (lo, hi) = if r == 0 { (u0, u1) } else { (v0, v1) };
        let (olo, ohi) = if o == 0 { (u0, u1) } else { (v0, v1) };
        if !(hi - lo).is_finite() {
            return Ok(None);
        }
        let c0 = if o == 0 { uv[0] } else { uv[1] };
        let width = ohi - olo;
        let d = if width.is_finite() { FALLBACK_REL * width } else { FALLBACK_REL * magnitude(c0) };
        let (plus, minus) = self.sheet_sides(f, &surf, o, c0, d)?;
        let mut normals: Vec<V3> = Vec::with_capacity(2 * (RING + 1));
        for (side, ok) in [(d, plus), (-d, minus)] {
            if !ok {
                continue;
            }
            let c = c0 + side;
            let probe = if o == 0 { [c, lo] } else { [lo, c] };
            if !surf.in_domain(probe) {
                continue;
            }
            for k in 0..=RING {
                let w = if k == RING { hi } else { lo + ((hi - lo) * k as f64) / RING as f64 };
                let at = if r == 0 { [w, c] } else { [c, w] };
                match surf.normal(at)? {
                    Some(n) => normals.push(orient(n)),
                    None => return Ok(None),
                }
            }
        }
        let mut sum = [0.0; 3];
        for n in &normals {
            sum = [sum[0] + n[0], sum[1] + n[1], sum[2] + n[2]];
        }
        let Some(mean) = unit3(sum) else { return Ok(None) };
        if normals.is_empty() || normals.iter().any(|n| dot3(*n, mean) < RING_AGREE || dot3(*n, mean).is_nan()) {
            return Ok(None);
        }
        Ok(Some((mean, true)))
    }

    /// Which sides `c0 + d` / `c0 - d` of the offset parameter `o` the face lies on, from its
    /// trim curves (module docs).
    fn sheet_sides(&self, f: FaceIx, surf: &Surf<'_>, o: usize, c0: f64, d: f64) -> Result<(bool, bool), IncidError> {
        let periodic = match *surf {
            Surf::Analytic(AnalyticSurface::Torus(_)) => true,
            Surf::Analytic(_) => o == 0,
            Surf::Nurbs(n) => {
                if o == 0 {
                    n.periodic_u()
                } else {
                    n.periodic_v()
                }
            }
        };
        if periodic {
            return Ok((true, true));
        }
        let body = self.body();
        let face = body.face(f).ok_or(IncidError::Eval)?;
        let (mut above, mut below) = (false, false);
        let margin = 4.0 * d;
        for &lx in face.loops() {
            for &c in body.r#loop(lx).ok_or(IncidError::Eval)?.coedges() {
                let (_, e, _) = self.coedge(c)?;
                let [t0, t1] = e.param_range();
                for k in 0..POLE_SAMPLES {
                    let t = if k + 1 == POLE_SAMPLES {
                        t1
                    } else {
                        t0 + ((t1 - t0) * k as f64) / (POLE_SAMPLES - 1) as f64
                    };
                    if let Some((w, _)) = self.trim_at(c, t) {
                        let x = if o == 0 { w[0] } else { w[1] };
                        above |= x > c0 + margin;
                        below |= x < c0 - margin;
                    }
                }
            }
        }
        if above || below {
            Ok((above, below))
        } else {
            Ok((true, true))
        }
    }

    /// The derivative scales `(Lu, Lv)` of face `f` (module docs).
    fn scales(&self, f: FaceIx, surf: &Surf<'_>) -> Result<(f64, f64), IncidError> {
        let num = |r: Result<f64, fid_num::NumError>| r.map_err(|_| IncidError::Eval);
        Ok(match *surf {
            Surf::Analytic(a) => match a {
                AnalyticSurface::Plane(_) => (1.0, 1.0),
                AnalyticSurface::Cylinder(c) => (c.radius(), 1.0),
                AnalyticSurface::Sphere(s) => (s.radius(), s.radius()),
                AnalyticSurface::Torus(t) => {
                    let (big, small) = t.radii();
                    (big + small, small)
                }
                AnalyticSurface::Cone(c) => {
                    let tan = num(fid_num::f::tan(c.half_angle()))?;
                    let mut lu = c.radius().abs();
                    let body = self.body();
                    let face = body.face(f).ok_or(IncidError::Eval)?;
                    for &lx in face.loops() {
                        for &ce in body.r#loop(lx).ok_or(IncidError::Eval)?.coedges() {
                            let (_, e, _) = self.coedge(ce)?;
                            for v in [e.start(), e.end()] {
                                let l = c.placement().to_local(self.vertex_point(v)?).map_err(|_| IncidError::Eval)?;
                                let rho = num(fid_num::f::hypot(l[0], l[1]))?;
                                if rho > lu {
                                    lu = rho;
                                }
                            }
                        }
                    }
                    let lu = if lu > 0.0 { lu } else { 1.0 };
                    (lu, num(fid_num::f::hypot(1.0, tan))?)
                }
            },
            Surf::Nurbs(n) => {
                let w = n.weights();
                (
                    nurbs_lip(n.degree_u(), n.knots_u().as_slice(), n.ctrl(), w)?,
                    nurbs_lip(n.degree_v(), n.knots_v().as_slice(), n.ctrl(), w)?,
                )
            }
        })
    }

    /// Whether an interior foot of a NURBS face lies on seam edge `e` (module docs).
    fn seam_test(
        &self,
        e: &Edge,
        cs: &[CoedgeIx],
        foot: V3,
        uv: [f64; 2],
        surf: &Surf<'_>,
    ) -> Result<Seam, IncidError> {
        let [t0, t1] = e.param_range();
        if let Some(curve) = e.curve() {
            let t = if let Some(a) = curve.as_analytic() {
                let Ok(f) = a.invert(foot) else { return Ok(Seam::Unsure) };
                let (lo, hi) = a.domain();
                if (hi - lo).is_finite() {
                    into_range(f.t, hi - lo, t0, t1)
                } else {
                    f.t
                }
            } else {
                let n = curve.as_nurbs().ok_or(IncidError::Eval)?;
                match invert_curve(n, foot) {
                    Ok(i) => i.t,
                    // Not certified: undecidable only when the foot could be on the curve
                    // (within MAP_TOL_M of its control box).
                    Err(_) => return Ok(if near_box(n.ctrl(), foot, MAP_TOL_M) { Seam::Unsure } else { Seam::Off }),
                }
            };
            let t = clamp(t, t0, t1);
            let at = match (curve.as_analytic(), curve.as_nurbs()) {
                (Some(a), _) => a.eval(t, 0),
                (None, Some(n)) => n.eval(t, 0),
                (None, None) => return Err(IncidError::Eval),
            }
            .map_err(|_| IncidError::Eval)?
            .p;
            let d = norm3(sub3(at, foot)).ok_or(IncidError::Eval)?;
            return Ok(if d <= SEAM_TOL_M { Seam::On(Some(t)) } else { Seam::Off });
        }
        // No 3-D curve: the coedges' trim curves in the parameter plane.
        for &c in cs {
            match self.pcurves.curves.get(c.index()) {
                Some(Ok(TrimCurve::Imported(curve))) => {
                    if let Some((o, d)) = curve.as_line() {
                        let dd = d[0] * d[0] + d[1] * d[1];
                        let t = clamp(((uv[0] - o[0]) * d[0] + (uv[1] - o[1]) * d[1]) / dd, t0, t1);
                        let w = [o[0] + t * d[0], o[1] + t * d[1]];
                        if norm3(sub3(surf.point(w)?, foot)).ok_or(IncidError::Eval)? <= SEAM_TOL_M {
                            return Ok(Seam::On(Some(t)));
                        }
                    } else if let Some(n) = curve.as_nurbs() {
                        let ((u0, u1), (v0, v1)) = surf.dynamic().domain();
                        let pad = [FALLBACK_REL * 1e3 * (u1 - u0), FALLBACK_REL * 1e3 * (v1 - v0)];
                        if in_box2(n.ctrl(), uv, pad) {
                            return Ok(Seam::Unsure);
                        }
                    }
                }
                _ => return Ok(Seam::Unsure),
            }
        }
        Ok(Seam::Off)
    }

    // ------------------------------------------------------------ the three cases

    fn interior(&self, f: FaceIx, id: &TopologyId, hit: &FaceHit) -> Result<Around, Undefined> {
        let (surf, _, _) = self.surface(f)?;
        let dev = deviation(&surf, hit.uv, hit.foot)?;
        let (uv, gap_m) = if dev <= MAP_TOL_M {
            (hit.uv, dev)
        } else {
            let (uv, dev) = self.inversion(&surf, id, hit.foot)?;
            self.within(f, dev, self.gap_limit_m)?;
            (uv, dev)
        };
        if let Surf::Nurbs(_) = surf {
            // A seam of a NURBS face may be a crease: route a foot on it to the edge rule.
            for eid in self.adj.edges_of_face(id)? {
                let cids = self.adj.coedges_of_edge(&eid)?;
                if cids.len() != 2 {
                    continue;
                }
                let mut cs = Vec::with_capacity(2);
                for cid in &cids {
                    let c = self.coedge_ix(cid)?;
                    if self.coedge(c)?.2 == f {
                        cs.push(c);
                    }
                }
                if cs.len() != 2 {
                    continue;
                }
                let e = match self.body().lookup(&eid) {
                    Some(EntityIx::Edge(e)) => self.body().edge(e).ok_or(IncidError::Eval)?,
                    _ => return Err(IncidError::Eval.into()),
                };
                match self.seam_test(e, &cs, hit.foot, uv, &surf)? {
                    Seam::Off => {}
                    Seam::On(t) => return self.at_edge(f, &eid, hit.foot, t, self.gap_limit_m),
                    Seam::Unsure => return Err(Undefined::Sign { reason: SignUndefined::Degenerate, entity: eid }),
                }
            }
        }
        match self.outward(f, uv)? {
            Some((normal, fallback)) => {
                let list = vec![Incident { normal, angle: TAU, fallback, gap_m }];
                Ok(Around { list, faces: vec![f], ..Around::default() })
            }
            None => Err(Undefined::Sign { reason: SignUndefined::Degenerate, entity: id.clone() }),
        }
    }

    /// The coedges of edge `id` sorted by (face ID, coedge ID), checked to be exactly two.
    fn two_uses(&self, id: &TopologyId) -> Result<Vec<(TopologyId, CoedgeIx)>, Undefined> {
        let ids = self.adj.coedges_of_edge(id)?;
        if ids.len() != 2 {
            let reason = if ids.len() < 2 { SignUndefined::Boundary } else { SignUndefined::NonManifold };
            return Err(Undefined::Sign { reason, entity: id.clone() });
        }
        let mut uses = Vec::with_capacity(2);
        for cid in &ids {
            let c = self.coedge_ix(cid)?;
            let (_, _, f) = self.coedge(c)?;
            let fid = self.body().face(f).ok_or(IncidError::Eval)?.id().clone();
            uses.push((fid, cid.clone(), c));
        }
        uses.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        Ok(uses.into_iter().map(|(f, _, c)| (f, c)).collect())
    }

    /// The edge rule; `t_hint` is the foot's edge parameter when the caller already has it, `limit` how far the
    /// edge may lie off a face.
    fn at_edge(
        &self,
        face: FaceIx,
        id: &TopologyId,
        foot: V3,
        t_hint: Option<f64>,
        limit: f64,
    ) -> Result<Around, Undefined> {
        let not_on = || Undefined::Error(IncidError::NotOnFace { entity: id.clone() });
        let e = match self.body().lookup(id) {
            Some(EntityIx::Edge(e)) => e,
            _ => return Err(not_on()),
        };
        // The edge must bound the hit face.
        let mut on_face = false;
        for cid in self.adj.coedges_of_edge(id)? {
            let (_, _, f) = self.coedge(self.coedge_ix(&cid)?)?;
            on_face |= f == face;
        }
        if !on_face {
            return Err(not_on());
        }
        let uses = self.two_uses(id)?;
        let edge = self.body().edge(e).ok_or(IncidError::Eval)?;
        let t = t_hint.or_else(|| self.edge_param(edge, foot));
        let mut out = Around::default();
        for (face, (fid, c)) in uses.into_iter().enumerate() {
            let (uv, gap_m) = self.nearest_uv(c, t, foot)?;
            let (_, _, f) = self.coedge(c)?;
            self.within(f, gap_m, limit)?;
            let Some((normal, fallback)) = self.outward(f, uv)? else {
                return Err(Undefined::Sign { reason: SignUndefined::Degenerate, entity: fid });
            };
            out.list.push(Incident { normal, angle: PI, fallback, gap_m });
            out.faces.push(f);
            out.on.push(self.surface(f)?.0.point(uv)?);
            if let Some(along) = t.and_then(|t| self.tangent(c, t, foot).ok().flatten()) {
                out.corners.push(Corner { face, from: cross3(normal, along), angle: None });
                if face == 0 {
                    out.joints.push(Joint { faces: [0, 1], along, leaves: true, knife: None });
                    out.complete = true;
                }
            }
        }
        if let ([a, b], [j], Some(t)) = (&out.list[..], &mut out.joints[..], t) {
            j.knife = side::opposed(a.normal, b.normal).then(|| self.knife(id, t));
        }
        Ok(out)
    }

    /// [`Incid::knife`] a little way along the edge from its end at `v`.
    fn knife_from(&self, e: EdgeIx, v: VertexIx) -> Option<Knife> {
        let edge = self.body().edge(e)?;
        let [t0, t1] = edge.param_range();
        let t = if edge.start() == v { t0 + (t1 - t0) * KNIFE_ALONG } else { t1 - (t1 - t0) * KNIFE_ALONG };
        Some(self.knife(edge.id(), t))
    }

    /// Whether the material or the space runs out between the two faces of edge `id`, at its parameter `t`: a step
    /// into each face leads behind the other one, or before it.
    fn knife(&self, id: &TopologyId, t: f64) -> Knife {
        let told = || {
            let Some(EntityIx::Edge(e)) = self.body().lookup(id) else { return None };
            let at = curve_point(self.body().edge(e)?.curve()?, t)?;
            let uses = self.two_uses(id).ok()?;
            let (mut sides, mut sure, mut far) = (Vec::with_capacity(2), DEFAULT_TOL_M, None);
            for (_, c) in uses {
                let f = self.coedge(c).ok()?.2;
                let (uv, gap) = self.nearest_uv(c, Some(t), at).ok()?;
                let into = cross3(self.outward(f, uv).ok()??.0, unit3(self.tangent(c, t, at).ok()??)?);
                // The parameters that lead along `into`.
                let [_, su, sv] = self.surface(f).ok()?.0.first(uv).ok()?;
                let (e, g, h) = (dot3(su, su), dot3(su, sv), dot3(sv, sv));
                let (a, b, det) = (dot3(su, into), dot3(sv, into), e * h - g * g);
                sides.push((f, uv, [(h * a - g * b) / det, (e * b - g * a) / det]));
                sure += 2.0 * gap;
                let reach = self.reach(f, at, into)?;
                far = if far.is_some_and(|x| x < reach) { far } else { Some(reach) };
            }
            let [a, b] = sides.as_slice() else { return None };
            let place = |(f, uv, d): &(FaceIx, [f64; 2], [f64; 2]), step: f64| -> Option<(V3, V3)> {
                let uv = [uv[0] + step * d[0], uv[1] + step * d[1]];
                Some((self.surface(*f).ok()?.0.point(uv).ok()?, self.outward(*f, uv).ok()??.0))
            };
            let mut step = KNIFE_STEP * sure;
            while step <= far? {
                if let (Some((p, m)), Some((q, n))) = (place(a, step), place(b, step)) {
                    // How far each place lies before the other face.
                    let (x, y) = (dot3(sub3(p, q), n), dot3(sub3(q, p), m));
                    if x.abs() > sure && y.abs() > sure {
                        return ((x < 0.0) == (y < 0.0)).then_some(if x < 0.0 { Knife::Material } else { Knife::Slit });
                    }
                }
                step *= 4.0;
            }
            None
        };
        told().unwrap_or(Knife::Unsure)
    }

    /// How far the edges of face `f` reach from `at` in the direction `into`.
    fn reach(&self, f: FaceIx, at: V3, into: V3) -> Option<f64> {
        let mut far = 0.0;
        for &lx in self.body().face(f)?.loops() {
            for &c in self.body().r#loop(lx)?.coedges() {
                let edge = self.coedge(c).ok()?.1;
                let [t0, t1] = edge.param_range();
                let Some(curve) = edge.curve() else { continue };
                // The edges that begin at the knife can turn away after a short while.
                let mut part = 1.0;
                for _ in 0..12 {
                    for t in [t0 + (t1 - t0) * part, t1 - (t1 - t0) * part] {
                        let d = dot3(sub3(curve_point(curve, t)?, at), into);
                        far = if d > far { d } else { far };
                    }
                    part *= 0.5;
                }
            }
        }
        Some(far)
    }

    fn at_vertex(&self, face_id: &TopologyId, id: &TopologyId) -> Result<Around, Undefined> {
        let not_on = || Undefined::Error(IncidError::NotOnFace { entity: id.clone() });
        let v = match self.body().lookup(id) {
            Some(EntityIx::Vertex(v)) => v,
            _ => return Err(not_on()),
        };
        let faces = self.adj.faces_of_vertex(id)?;
        if !faces.contains(face_id) {
            return Err(not_on());
        }
        let at = self.vertex_point(v)?;
        // Edges of the vertex that count (pole edges do not), each with exactly two uses.
        let mut edges: Vec<EdgeIx> = Vec::new();
        for eid in self.adj.edges_of_vertex(id)? {
            let e = match self.body().lookup(&eid) {
                Some(EntityIx::Edge(e)) => e,
                _ => return Err(IncidError::Eval.into()),
            };
            let mut all_pole = true;
            for cid in self.adj.coedges_of_edge(&eid)? {
                all_pole &= self.is_pole(self.coedge_ix(&cid)?)?;
            }
            if all_pole {
                continue;
            }
            self.two_uses(&eid)?;
            edges.push(e);
        }
        let mut fan = Fan::new(edges.len());
        let mut out = Around::default();
        // Per end of an edge at the vertex: the entry that runs along it, its direction, whether it leaves.
        let mut ways: Vec<(EdgeIx, bool, usize, V3, bool)> = Vec::new();
        for fid in &faces {
            let f = self.face_ix(fid)?;
            let corners = self.corners(f, fid, v)?;
            let first = out.list.len();
            // One, or one for every part where the face has a corner at its own seam.
            let mut parts: Vec<Part> = Vec::new();
            for &(c_in, c_out) in &corners {
                let (co_out, e_out, _) = self.coedge(c_out)?;
                let (co_in, e_in, _) = self.coedge(c_in)?;
                let (ts_out, _) = coedge_params(co_out, e_out);
                let (_, te_in) = coedge_params(co_in, e_in);
                let Some(k) = self.part_of(f, &mut parts, (c_in, te_in), (c_out, ts_out), at)? else {
                    return Err(Undefined::Sign { reason: SignUndefined::Degenerate, entity: fid.clone() });
                };
                let part = parts.get_mut(k).ok_or(IncidError::Eval)?;
                let entry = first + k;
                let d_out = self.tangent(c_out, ts_out, at)?;
                let d_in = self.tangent(c_in, te_in, at)?;
                let theta = match (d_out, d_in) {
                    (Some(a), Some(b)) => corner_angle(part.normal, b, a)?,
                    _ => None,
                };
                let Some(theta) = theta else {
                    return Err(Undefined::Sign { reason: SignUndefined::Degenerate, entity: id.clone() });
                };
                part.angle += theta;
                if let (Some(from), Some(into)) = (d_out, d_in) {
                    out.corners.push(Corner { face: entry, from, angle: Some(theta) });
                    ways.push((co_out.edge(), co_out.sense() == Sense::Same, entry, from, true));
                    ways.push((co_in.edge(), co_in.sense() == Sense::Reversed, entry, into, false));
                }
                let ia = edges.iter().position(|&x| x == co_in.edge());
                let ib = edges.iter().position(|&x| x == co_out.edge());
                if let (Some(ia), Some(ib)) = (ia, ib) {
                    fan.join(ia, ib);
                }
            }
            for Part { normal, fallback, angle, gap_m, on } in parts {
                let valid = angle > 0.0 && angle <= TAU;
                if !valid {
                    return Err(Undefined::Sign { reason: SignUndefined::Degenerate, entity: fid.clone() });
                }
                out.list.push(Incident { normal, angle, fallback, gap_m });
                out.faces.push(f);
                out.on.push(on);
            }
        }
        if !fan.single() {
            return Err(Undefined::Sign { reason: SignUndefined::NonManifoldVertex, entity: id.clone() });
        }
        if out.list.is_empty() {
            return Err(IncidError::BrokenLoop { face: face_id.clone() }.into());
        }
        for (k, a) in ways.iter().enumerate() {
            if let Some(b) = ways.iter().skip(k + 1).find(|b| (b.0, b.1) == (a.0, a.1)) {
                let knife = match (out.list.get(a.2), out.list.get(b.2)) {
                    (Some(m), Some(n)) if side::opposed(m.normal, n.normal) => self.knife_from(a.0, v),
                    _ => None,
                };
                out.joints.push(Joint { faces: [a.2, b.2], along: a.3, leaves: a.4, knife });
            }
        }
        out.complete = 2 * out.joints.len() == ways.len();
        Ok(out)
    }

    /// The corners of face `f` at vertex `v`: `(incoming, outgoing)` coedge pairs, pole
    /// coedges passed over, in loop order.
    fn corners(&self, f: FaceIx, fid: &TopologyId, v: VertexIx) -> Result<Vec<(CoedgeIx, CoedgeIx)>, IncidError> {
        let body = self.body();
        let face = body.face(f).ok_or(IncidError::Eval)?;
        let broken = || IncidError::BrokenLoop { face: fid.clone() };
        let mut out = Vec::new();
        for &lx in face.loops() {
            let cs = body.r#loop(lx).ok_or(IncidError::Eval)?.coedges();
            let m = cs.len();
            let mut pole = Vec::with_capacity(m);
            for &c in cs {
                pole.push(self.is_pole(c)?);
            }
            for i in 0..m {
                let (Some(&ci), Some(&pi)) = (cs.get(i), pole.get(i)) else { return Err(IncidError::Eval) };
                let (co, e, _) = self.coedge(ci)?;
                if pi || ends(co, e).1 != v {
                    continue;
                }
                let mut next = None;
                for step in 1..=m {
                    let k = (i + step) % m;
                    let (Some(&ck), Some(&pk)) = (cs.get(k), pole.get(k)) else { return Err(IncidError::Eval) };
                    let (cok, ek, _) = self.coedge(ck)?;
                    if ends(cok, ek).0 != v {
                        return Err(broken());
                    }
                    if !pk {
                        next = Some(ck);
                        break;
                    }
                }
                out.push((ci, next.ok_or_else(broken)?));
            }
        }
        Ok(out)
    }

    /// The tangent of coedge `c` in its direction at edge parameter `t` (an end at vertex
    /// point `at`): the 3-D curve derivative when the curve passes within [`MAP_TOL_M`] of
    /// `at`, else `Su du + Sv dv` from the trim curve; `None` when zero; an error when neither
    /// reproduces the vertex.
    fn tangent(&self, c: CoedgeIx, t: f64, at: V3) -> Result<Option<V3>, IncidError> {
        let (co, e, f) = self.coedge(c)?;
        let sign = match co.sense() {
            Sense::Same => 1.0,
            Sense::Reversed => -1.0,
        };
        if let Some(curve) = e.curve() {
            let d = match (curve.as_analytic(), curve.as_nurbs()) {
                (Some(a), _) => a.eval(t, 1),
                (None, Some(n)) => n.eval(t, 1),
                (None, None) => return Err(IncidError::Eval),
            }
            .map_err(|_| IncidError::Eval)?;
            let near = norm3(sub3(d.p, at)).is_some_and(|x| x <= self.gap_limit_m);
            if near {
                let d1 = d.d1.ok_or(IncidError::Eval)?;
                let tan = scale3(d1, sign);
                if !finite3(tan) {
                    return Err(IncidError::Eval);
                }
                if tan.iter().any(|x| *x != 0.0) {
                    return Ok(Some(tan));
                }
            }
        }
        let (surf, _, id) = self.surface(f)?;
        let Some((uv, Some(duv))) = self.trim_at(c, t) else {
            return Err(IncidError::Mapping { face: id.clone(), deviation_m: f64::INFINITY });
        };
        let [p, su, sv] = surf.first(uv)?;
        let dev = norm3(sub3(p, at)).ok_or(IncidError::Eval)?;
        if dev > self.gap_limit_m {
            return Err(IncidError::Mapping { face: id.clone(), deviation_m: dev });
        }
        let tan: V3 = core::array::from_fn(|k| sign * (duv[0] * su[k] + duv[1] * sv[k]));
        if !finite3(tan) {
            return Err(IncidError::Eval);
        }
        Ok(tan.iter().any(|x| *x != 0.0).then_some(tan))
    }
}

fn curve_point(curve: &CurveDef, t: f64) -> Option<V3> {
    let d = match (curve.as_analytic(), curve.as_nurbs()) {
        (Some(a), _) => a.eval(t, 0),
        (None, Some(n)) => n.eval(t, 0),
        (None, None) => return None,
    };
    d.ok().map(|d| d.p)
}

/// Distance from the surface point at `uv` to `point`.
fn deviation(surf: &Surf<'_>, uv: [f64; 2], point: V3) -> Result<f64, IncidError> {
    norm3(sub3(surf.point(uv)?, point)).ok_or(IncidError::Eval)
}

/// `t` moved by whole periods `w` into `[t0, t1]`; outside by less than a period, the nearer
/// end (cyclically).
fn into_range(t: f64, w: f64, t0: f64, t1: f64) -> f64 {
    let s = t - w * ((t - t0) / w).floor();
    if s <= t1 {
        return clamp(s, t0, t1);
    }
    // `s` lies in (t1, t0 + w): past the end by `s - t1`, before the start by `t0 + w - s`.
    if s - t1 <= (t0 + w) - s {
        t1
    } else {
        t0
    }
}

/// A derived polyline (vertices `uv` at monotone edge parameters `ts`) at `t`: the segment
/// containing `t` (clamped to the ends), interpolated linearly; `duv/dt` of that segment.
fn interpolate(uv: &[[f64; 2]], ts: &[f64], t: f64) -> Option<([f64; 2], Option<[f64; 2]>)> {
    let n = uv.len();
    if n == 0 || ts.len() != n {
        return None;
    }
    if n == 1 {
        return Some((*uv.first()?, None));
    }
    let first = *ts.first()?;
    let last = *ts.last()?;
    let rising = last >= first;
    // Index of the first vertex past `t` in the polyline's direction (binary search).
    let past = |x: f64| if rising { x > t } else { x < t };
    let (mut lo, mut hi) = (0usize, n);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if past(*ts.get(mid)?) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let k = if lo == 0 {
        0
    } else if lo >= n {
        n - 2
    } else {
        lo - 1
    };
    let (a, b) = (*uv.get(k)?, *uv.get(k + 1)?);
    let (ta, tb) = (*ts.get(k)?, *ts.get(k + 1)?);
    let dt = tb - ta;
    if dt == 0.0 {
        return Some((a, None));
    }
    let s = clamp((t - ta) / dt, 0.0, 1.0);
    let at = [a[0] + s * (b[0] - a[0]), a[1] + s * (b[1] - a[1])];
    let d = [(b[0] - a[0]) / dt, (b[1] - a[1]) / dt];
    Some((at, Some(d)))
}

/// Interior angle at a corner: from the outgoing tangent `out` to the reversed incoming
/// tangent `-inc`, both projected into the plane of the unit normal `n`, counter-clockwise
/// about `n`, in `[ANGLE_EPS, 2 pi - ANGLE_EPS]`; `None` when a projected tangent vanishes or
/// the angle is within [`ANGLE_EPS`] of `0` or `2 pi`.
fn corner_angle(n: V3, inc: V3, out: V3) -> Result<Option<f64>, IncidError> {
    let project = |d: V3| sub3(d, scale3(n, dot3(d, n)));
    let (Some(a), Some(b)) = (unit3(project(out)), unit3(project([-inc[0], -inc[1], -inc[2]]))) else {
        return Ok(None);
    };
    let y = dot3(n, cross3(a, b));
    let x = dot3(a, b);
    let mut theta = fid_num::f::atan2(y, x).map_err(|_| IncidError::Eval)?;
    if theta < 0.0 {
        theta += TAU;
    }
    Ok((theta >= ANGLE_EPS && TAU - theta >= ANGLE_EPS).then_some(theta))
}

/// `sqrt(NEAR_REL)`: below this relative derivative a direction collapses (module docs).
const NEAR_SQRT: f64 = 1e-3;

/// Outcome of the seam test of an interior foot.
enum Seam {
    /// Not on the seam.
    Off,
    /// On the seam, with its edge parameter when known.
    On(Option<f64>),
    /// Cannot be decided exactly.
    Unsure,
}

/// Lipschitz bound `2 p (w_max / w_min) diam / dmin` of one direction of a NURBS surface
/// (`diam` the diagonal of the control points' box, `dmin` the least positive
/// `knot[i + p] - knot[i]`), inflated by `1 + 2^-20`.
fn nurbs_lip(degree: usize, knots: &[f64], ctrl: &[[f64; 3]], weights: Option<&[f64]>) -> Result<f64, IncidError> {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for c in ctrl {
        for (k, x) in c.iter().enumerate() {
            if *x < lo[k] {
                lo[k] = *x;
            }
            if *x > hi[k] {
                hi[k] = *x;
            }
        }
    }
    let diam = norm3(sub3(hi, lo)).ok_or(IncidError::Eval)?;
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
            if w > wmax {
                wmax = w;
            }
        }
    }
    let l = ((2.0 * degree as f64) * (wmax / wmin)) * (diam / dmin);
    if l.is_finite() && l > 0.0 {
        Ok(l * LIPSCHITZ_INFLATE)
    } else {
        Err(IncidError::Eval)
    }
}

/// Whether `q` lies within `pad` of the box of the control points.
fn near_box(ctrl: &[[f64; 3]], q: V3, pad: f64) -> bool {
    (0..3).all(|k| {
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for c in ctrl {
            if c[k] < lo {
                lo = c[k];
            }
            if c[k] > hi {
                hi = c[k];
            }
        }
        (lo - pad..=hi + pad).contains(&q[k])
    })
}

/// Whether `uv` lies within `pad` of the box of the (2-D) control points.
fn in_box2(ctrl: &[[f64; 3]], uv: [f64; 2], pad: [f64; 2]) -> bool {
    (0..2).all(|k| {
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for c in ctrl {
            if c[k] < lo {
                lo = c[k];
            }
            if c[k] > hi {
                hi = c[k];
            }
        }
        (lo - pad[k]..=hi + pad[k]).contains(&uv[k])
    })
}

/// Union-find over the edges of a vertex, joined by the corners between them.
struct Fan {
    parent: Vec<usize>,
}

impl Fan {
    fn new(n: usize) -> Fan {
        Fan { parent: (0..n).collect() }
    }

    fn root(&self, mut i: usize) -> usize {
        // Every step moves to a smaller index, so at most `n` steps.
        for _ in 0..self.parent.len() {
            match self.parent.get(i) {
                Some(&p) if p != i => i = p,
                _ => break,
            }
        }
        i
    }

    fn join(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.root(a), self.root(b));
        let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
        if let Some(p) = self.parent.get_mut(hi) {
            *p = lo;
        }
    }

    /// True when every edge is in one fan (or there are no edges).
    fn single(&self) -> bool {
        (0..self.parent.len()).all(|i| self.root(i) == 0)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn corner_angles() {
        let z = [0.0, 0.0, 1.0];
        // Square, counter-clockwise about +z: in along +x, out along +y.
        let a = corner_angle(z, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]).unwrap().unwrap();
        assert!((a - FRAC_PI_2).abs() < 1e-15);
        // Reflex corner: in along +x, out along -y.
        let a = corner_angle(z, [1.0, 0.0, 0.0], [0.0, -1.0, 0.0]).unwrap().unwrap();
        assert!((a - 3.0 * FRAC_PI_2).abs() < 1e-15);
        // Straight through: pi.
        let a = corner_angle(z, [0.0, 1.0, 0.0], [0.0, 1.0, 0.0]).unwrap().unwrap();
        assert!((a - PI).abs() < 1e-15);
        // A cusp (out reverses in) has no angle; a normal-only tangent neither.
        assert_eq!(corner_angle(z, [1.0, 0.0, 0.0], [-1.0, 0.0, 0.0]).unwrap(), None);
        assert_eq!(corner_angle(z, [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]).unwrap(), None);
        // Within ANGLE_EPS of 0 or 2 pi: refused (out turns back along in, up to 1e-10 rad).
        let tiny = 1e-10;
        assert_eq!(corner_angle(z, [1.0, 0.0, 0.0], [-1.0, tiny, 0.0]).unwrap(), None);
        assert_eq!(corner_angle(z, [1.0, 0.0, 0.0], [-1.0, -tiny, 0.0]).unwrap(), None);
        // Just outside the margin: kept.
        let a = corner_angle(z, [1.0, 0.0, 0.0], [-1.0, 1e-6, 0.0]).unwrap().unwrap();
        assert!(a > 0.0 && a < 2e-6, "{a}");
    }

    #[test]
    fn range_shift() {
        assert_eq!(into_range(0.5, TAU, 0.0, TAU), 0.5);
        assert!((into_range(0.5 - TAU, TAU, 0.0, TAU) - 0.5).abs() < 1e-15);
        assert!((into_range(0.5, TAU, TAU, 2.0 * TAU) - (0.5 + TAU)).abs() < 1e-14);
        // Range [0, 1]: 1.1 is past the end, 6.2 is just before the start.
        assert_eq!(into_range(1.1, TAU, 0.0, 1.0), 1.0);
        assert_eq!(into_range(6.2, TAU, 0.0, 1.0), 0.0);
    }

    #[test]
    fn polyline_interpolation() {
        let uv = [[0.0, 0.0], [1.0, 0.0], [1.0, 2.0]];
        let ts = [0.0, 1.0, 3.0];
        let (p, d) = interpolate(&uv, &ts, 2.0).unwrap();
        assert_eq!(p, [1.0, 1.0]);
        assert_eq!(d, Some([0.0, 1.0]));
        assert_eq!(interpolate(&uv, &ts, -1.0).unwrap().0, [0.0, 0.0]);
        assert_eq!(interpolate(&uv, &ts, 9.0).unwrap().0, [1.0, 2.0]);
        // Decreasing parameters (a reversed coedge).
        let ts = [3.0, 2.0, 0.0];
        let (p, _) = interpolate(&uv, &ts, 1.0).unwrap();
        assert_eq!(p, [1.0, 1.0]);
    }

    #[test]
    fn fan_components() {
        let mut f = Fan::new(3);
        assert!(!f.single());
        f.join(2, 1);
        f.join(1, 0);
        assert!(f.single());
        let mut g = Fan::new(4);
        g.join(0, 1);
        g.join(2, 3);
        assert!(!g.single());
        assert!(Fan::new(0).single());
    }
}
