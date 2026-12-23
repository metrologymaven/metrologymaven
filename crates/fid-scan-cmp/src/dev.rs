//! The signed deviation of one actual point from a nominal surface, and its batch form (spec
//! node `SCAN.CMP.DEV.PRIM`). This is the only definition of a deviation in the program and
//! the only path that fills a [`DeviationField`].
//!
//! # The nominal
//!
//! A [`NominalRef`] is a mesh ([`SignTarget`]: GEO.DIST.MESH closest point with the
//! GEO.DIST.SIGN pseudo-normals) or a set of faces of a CAD body ([`FaceSetTarget`],
//! GEO.DIST.FACE.BODY; for a whole body or one face pass the target's `set()`).
//!
//! # The value
//!
//! Let `a` be the actual point, `f` its closest point on the nominal and `n_f` the outward
//! unit normal there: the surface normal inside a triangle or face, the GEO.DIST.SIGN
//! pseudo-normal (the sum of the incident faces' unit normals, weighted with their angles) on
//! an edge or a vertex.
//!
//! - [`Method::Shortest`]: the distance `|a - f|`, positive on the material-outside side as
//!   GEO.DIST.SIGN decides it.
//! - [`Method::Normal`]: `(a - f) . n_f`. Inside a triangle or face this is the same number up
//!   to rounding. At a convex edge it is smaller than the distance.
//!
//! # No value
//!
//! In this order, the first that applies:
//!
//! 1. [`NoMatchReason::BeyondDistance`]: nothing of the nominal lies within `max_distance`.
//! 2. [`NoMatchReason::NoSide`]: the nominal has no outward side at `f` for another reason than
//!    an open boundary (a non-manifold or misoriented mesh, a degenerate triangle, a cone
//!    apex). A point there gets no value; a guessed sign would be a wrong value of record. With method
//!    `normal` also: `f` lies on a knife, an edge of a body where two faces meet at angle 0, and `a` ahead of it.
//!    The side is known there and method `shortest` gives it, but no direction is the outward one.
//! 3. [`NoMatchReason::OffEdge`], method `normal` only: `f` lies on an **open boundary** of the
//!    nominal. That is an edge with one face, a vertex touching such an edge, or, for a set of
//!    some faces of a body, an edge or vertex that also touches a face outside the set.
//!    Of a measured mesh ([`NominalRef::ActualMesh`]) the rim itself still counts: a point right above it, to
//!    [`UNSURE_MAX_M`], has a value. A measured cloud has no border; there `a` must not be further beside its
//!    nearest neighbour than that neighbour is from its own fourth [unverified on real scans].
//! 4. [`NoMatchReason::Angle`]: the actual point has a normal and it makes an angle greater
//!    than `max_angle` with `n_f`. Where `n_f` is not defined (an open boundary, method
//!    `shortest`) the normal of the hit triangle or face is used, and ahead of a knife that of either
//!    face there, whichever is nearer.
//! 5. [`NoMatchReason::NoSide`], method `shortest` only: the sign query at the point finds no
//!    side. Either rounding could change the sign and the distance is more than
//!    [`UNSURE_MAX_M`] (below that the sign of `(a - f) . n_f` is used, which is wrong by at
//!    most twice that distance), or the mesh's side is undefined at a near tie of closest points.
//!
//! [`NoMatchReason::NotJudged`] is another matter: the search for the closest point on a CAD face ended
//! without an answer ([`fid_geo_dist::BodyError::of_the_point`]). The point may well have a deviation, so
//! [`DeviationField::not_judged`] names every such point and says why. A batch with more than one such
//! point, and more than one in [`NOT_JUDGED_LIMIT`] of its compared points, is refused.
//!
//! **Method `shortest` on an open boundary** returns the distance without a sign, so never a
//! negative value: a border has no inside. That holds for a set of some of a body's faces too.
//! At its border the body's own sign rule cannot be used, because it is only proved for the
//! closest point of the whole body: a point outside the body could get a negative value.
//! The sign is always the local side of the selected faces at `f`, not whether the point is
//! inside the body: under an overhang of a non-convex body a point outside it can be below a
//! selected face and get a negative value.
//!
//! **On the border or not** is GEO.DIST's answer. A point exactly above a border (the foot is
//! both the end of the face and the foot of the perpendicular) counts as on the border for a
//! mesh and as inside the face for CAD. CAD keeps the foot inside the face for points up to
//! about 1e-12 m beyond the rim (the side band of GEO.DIST.FACE.ONE).
//!
//! # Edges off their faces
//!
//! An edge of an imported body can lie some micrometres off a face it bounds. A deviation with its foot there is
//! uncertain by that distance. [`DeviationField::at_loose_edges`] names every point with a value where it
//! is more than [`LOOSE_EDGE_M`]. Where it is too large ([`fid_geo_dist::Incid::gap_limit_m`]) the point is
//! not judged.
//!
//! # Angle
//!
//! `acos` of the clamped dot product of the two unit normals. Near 0 and near pi it resolves
//! about 2e-8 rad, so a smaller cutoff than that cannot be relied on.
//!
//! # Batch (REQ-SCAN.CMP.DEV.PRIM-005)
//!
//! Each point's result depends on that point, the nominal and the parameters only. The block
//! loop is GEO.DIST.BATCH's [`map_indexed`], so thread count, block size and schedule cannot
//! change a byte, and the error returned is that of the lowest failing index. The actual
//! normals are the point set's own; its type has checked that they are unit vectors.
//!
//! The method, the distance and the angle are read from the [`FieldProvenance`], and its
//! algorithm ID ([`Method::algorithm`]) and nominal kind are checked, so a field cannot record
//! another method, distance, angle, nominal kind or algorithm than it was computed with. The
//! digests and the alignment it names are the caller's to get right.
//!
//! # Determinism (D0, KNP-1)
//!
//! Binary64 `+ - * /` one operation at a time, no FMA, `fid_num::f` for `sqrt`, `acos` and the
//! clamp, no hash containers. Nothing panics.

pub mod curve;
pub mod place;
pub mod stream;
use core::f64::consts::PI;
use core::fmt;
use core::sync::atomic::AtomicBool;

use fid_geo_dist::batch::{map_indexed, BatchConfig, MapError, BLOCK_QUANTUM, MAX_BLOCK};
use fid_geo_dist::mesh::COORD_LIMIT;
use fid_geo_dist::{
    cad_sign, FaceFeature, FaceHit, FaceSetTarget, Feature, FootSide, Incident, MeshHit, MeshProjection, MeshQuery,
    ProjectionOptions, ProjectionTarget, SignStatus, SignTarget, SignUndefined, Unanswered, Undefined, FOOT_ERROR_M,
    MAP_TOL_M,
};
use fid_geo_frame::require_same_frame_ref;
use fid_geo_index::RayShear;
use fid_geo_types::points::is_unit_normal;
use fid_geo_types::{ElementKind, FrameRef, PointSet};

use crate::error::{DevError, PointError};
use crate::field::{DeviationField, FieldBuilder, FieldProvenance};

type V3 = [f64; 3];

/// The largest distance in metres at which a point keeps its value although rounding could
/// change the sign (method `shortest`). Ten times the accuracy of a CAD foot
/// ([`FOOT_ERROR_M`]), so that points on a CAD face keep their value.
pub const UNSURE_MAX_M: f64 = 1e-8;

/// A field is refused when more than one point and more than one in this many of the compared points are not judged
/// ([`NoMatchReason::NotJudged`]): its statistics would then stand for another surface than was asked for.
pub const NOT_JUDGED_LIMIT: u64 = 20;

/// An edge that lies farther than this off a face it bounds makes the deviations measured to it uncertain
/// enough to be told, metres.
pub const LOOSE_EDGE_M: f64 = MAP_TOL_M;

/// How a deviation is measured (REQ-SCAN.CMP.DEV-001). Its wire name is recorded in the
/// field provenance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Method {
    /// `(a - f) . n_f` at the closest-point foot `f`.
    Normal,
    /// Signed Euclidean distance to the closest point.
    Shortest,
}

impl Method {
    /// Every method, in declaration order.
    pub const ALL: [Method; 2] = [Method::Normal, Method::Shortest];

    /// The stable wire name: `normal` or `shortest`.
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Normal => "normal",
            Method::Shortest => "shortest",
        }
    }

    /// The algorithm ID a field computed with this method records. Its version goes up with
    /// every change that can change a value (1.0.1: the side of a CAD face on a torus whose seam is
    /// cut away in part, GEO.CAD.TOPO.TRIM; 1.0.2: the side of a point beside an edge that lies off its
    /// faces, GEO.DIST.FACE.INCID; 1.0.3: the distance beyond the end of a seam on a closed spline face,
    /// GEO.DIST.FACE.ONE; 1.0.4: the side at an edge whose two faces meet at angle 0, and at a corner on the seam of a
    /// spline face, GEO.DIST.FACE.INCID; 1.0.5: the side at an edge of a mesh whose file splits its surface, GEO.DIST.SIGN;
    /// 1.0.7: no value beyond the rim of a measured mesh or cloud).
    pub fn algorithm(self) -> &'static str {
        match self {
            Method::Normal => "scan.cmp_dev.normal@1.0.7",
            Method::Shortest => "scan.cmp_dev.shortest@1.0.7",
        }
    }

    /// The IDs that fields of earlier versions carry. Most of their values are the same.
    pub fn earlier(self) -> [&'static str; 6] {
        match self {
            Method::Normal => [
                "scan.cmp_dev.normal@1.0.0",
                "scan.cmp_dev.normal@1.0.1",
                "scan.cmp_dev.normal@1.0.2",
                "scan.cmp_dev.normal@1.0.3",
                "scan.cmp_dev.normal@1.0.5",
                "scan.cmp_dev.normal@1.0.6",
            ],
            Method::Shortest => [
                "scan.cmp_dev.shortest@1.0.0",
                "scan.cmp_dev.shortest@1.0.1",
                "scan.cmp_dev.shortest@1.0.2",
                "scan.cmp_dev.shortest@1.0.3",
                "scan.cmp_dev.shortest@1.0.5",
                "scan.cmp_dev.shortest@1.0.6",
            ],
        }
    }
}

impl fmt::Display for Method {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why a point has no value (REQ-SCAN.CMP.DEV-002). The field stores only the status
/// `NO_MATCH`, not the reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NoMatchReason {
    /// No nominal point within the maximum search distance.
    BeyondDistance,
    /// The actual normal is further than the angle cutoff from the nominal normal.
    Angle,
    /// Method `normal` and the foot point lies on an open boundary of the nominal.
    OffEdge,
    /// The nominal has no certain outward side at the foot point.
    NoSide,
    /// The search for the closest point ended without an answer, and why.
    NotJudged(Unanswered),
}

/// The result of the deviation primitive for one actual point: a signed deviation in
/// metres (positive on the material-outside side of the nominal), no match, or excluded.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DevResult {
    /// A value of record in metres. Must be finite (`scan.cmp.non_finite` otherwise).
    Valid(f64),
    /// No value (REQ-SCAN.CMP.DEV-002).
    NoMatch(NoMatchReason),
    /// Not compared, for example a vertex used only by synthesized triangles
    /// (REQ-SCAN.CMP.DEV-004). The primitive never returns it; a caller sets it.
    Excluded,
}

/// The parameters of a deviation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DevParams {
    /// Measurement method.
    pub method: Method,
    /// Maximum search distance in metres, finite and above zero.
    pub max_distance: f64,
    /// Largest angle in radians between the actual and the nominal normal, in `[0, PI]`.
    pub max_angle: f64,
}

impl DevParams {
    /// The parameters a field with this provenance is computed with.
    pub fn of(p: &FieldProvenance) -> DevParams {
        DevParams { method: p.method, max_distance: p.max_distance_m, max_angle: p.max_angle_rad }
    }

    fn check(&self) -> Result<(), DevError> {
        if !(self.max_distance.is_finite() && self.max_distance > 0.0) {
            return Err(DevError::InvalidParameter { name: "max_distance" });
        }
        if !(0.0..=PI).contains(&self.max_angle) {
            return Err(DevError::InvalidParameter { name: "max_angle" });
        }
        Ok(())
    }
}

/// The nominal surface, or one station of a planar nominal curve (SCAN.SECT.WHISK).
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub enum NominalRef<'r, 'n> {
    /// Faces of a CAD body.
    Cad(&'r FaceSetTarget<'n>),
    /// A triangle mesh with its pseudo-normals.
    Mesh(&'r SignTarget<'n>),
    ActualMesh(&'r SignTarget<'n>),
    OrientedCloud(&'r stream::OrientedCloud),
    /// One station of a planar curve cut from a nominal, for sections.
    PlanarCurve(&'r curve::CurveStation),
}

impl NominalRef<'_, '_> {
    fn sign_rule(self) -> Option<&'static str> {
        match self {
            Self::ActualMesh(_) => Some("winding_normal"),
            Self::OrientedCloud(_) => Some("reference_normal"),
            _ => None,
        }
    }
    /// The frame of the nominal's coordinates.
    pub fn frame(&self) -> FrameRef {
        match self {
            NominalRef::Cad(c) => ProjectionTarget::frame(*c),
            NominalRef::OrientedCloud(c) => c.frame,
            NominalRef::PlanarCurve(c) => c.frame(),
            NominalRef::Mesh(m) | NominalRef::ActualMesh(m) => ProjectionTarget::frame(*m),
        }
    }

    /// The element kind a field's provenance records for this nominal.
    pub fn kind(&self) -> ElementKind {
        match self {
            NominalRef::Cad(_) | NominalRef::PlanarCurve(_) => ElementKind::CadBodyRef,
            NominalRef::OrientedCloud(_) => ElementKind::PointCloud,
            NominalRef::Mesh(_) | NominalRef::ActualMesh(_) => ElementKind::Mesh,
        }
    }
}

// ------------------------------------------------------------------ vectors

fn sub(a: &V3, b: &V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: &V3, b: &V3) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

fn cross(a: &V3, b: &V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// `v / |v|`, or `None` for a zero or non-finite vector. Scaled by exact powers of two first,
/// so that the squares neither overflow nor underflow.
fn unit(v: &V3) -> Option<V3> {
    if !v.iter().all(|x| x.is_finite()) {
        return None;
    }
    let mut m = 0.0;
    for x in v {
        if x.abs() > m {
            m = x.abs();
        }
    }
    if m == 0.0 {
        return None;
    }
    let mut w = *v;
    // Each loop is bounded by the exponent range.
    while m >= 2.0 {
        w = [w[0] * 0.5, w[1] * 0.5, w[2] * 0.5];
        m *= 0.5;
    }
    while m < 1.0 {
        w = [w[0] * 2.0, w[1] * 2.0, w[2] * 2.0];
        m *= 2.0;
    }
    let len = fid_num::f::sqrt(dot(&w, &w)).ok()?;
    Some([w[0] / len, w[1] / len, w[2] / len])
}

// ------------------------------------------------------------------ the foot

/// What the nominal says about the foot point.
enum Side {
    /// The outward unit normal.
    Normal(V3),
    /// An open boundary; the unit normal of the hit triangle or face.
    Border(V3),
    /// The side alone: the nominal runs out in a knife there and has no outward normal ([`FootSide::Known`]). The
    /// faces are those at the foot.
    Known { outside: bool, faces: Incidents },
    /// No side.
    None,
}

/// The closest point and the side there.
struct Foot {
    point: V3,
    distance: f64,
    side: Side,
}

fn mesh_side(t: &SignTarget<'_>, hit: &MeshHit) -> Result<Side, PointError> {
    let (mesh, normals) = (t.target().mesh(), t.normals());
    let tri = mesh.triangle(hit.tri).ok_or(PointError::Inconsistent)?;
    let corner = |k: usize| tri.get(k).copied().ok_or(PointError::Inconsistent);
    let face = || -> Result<Option<V3>, PointError> {
        if normals.triangle(hit.tri).ok_or(PointError::Inconsistent)?.is_some() {
            return Ok(None);
        }
        let at = |k: usize| corner(k).and_then(|v| mesh.vertex(v).ok_or(PointError::Inconsistent));
        let (a, b, c) = (at(0)?, at(1)?, at(2)?);
        Ok(unit(&cross(&sub(&b, &a), &sub(&c, &a))))
    };
    let feature = match hit.feature {
        Feature::Interior => {
            return Ok(face()?.map_or(Side::None, Side::Normal));
        }
        Feature::Edge(e) => {
            let k = usize::from(e);
            let (a, b) = (corner(k)?, corner((k + 1) % 3)?);
            normals.edge(a, b).ok_or(PointError::Inconsistent)?.feature
        }
        Feature::Vertex(v) => *normals.vertex(corner(usize::from(v))?).ok_or(PointError::Inconsistent)?,
    };
    Ok(match feature.status {
        None => unit(&feature.normal).map_or(Side::None, Side::Normal),
        Some(SignUndefined::Boundary) => face()?.map_or(Side::None, Side::Border),
        Some(_) => Side::None,
    })
}

/// The incident faces' unit normals and angles at a CAD foot.
type Incidents = Vec<(V3, f64)>;

/// A result, and how far the edge at the foot lies off its faces ([`fid_geo_dist::Incident::gap_m`]).
type Judged = (DevResult, f64);

fn weighted(list: &[(V3, f64)]) -> Option<V3> {
    let mut s = [0.0; 3];
    for (n, a) in list {
        s = [s[0] + a * n[0], s[1] + a * n[1], s[2] + a * n[2]];
    }
    unit(&s)
}

/// Whether the foot's edge or vertex also touches a face of the body that is not in the set.
fn touches_other_face(c: &FaceSetTarget<'_>, hit: &FaceHit) -> Result<bool, PointError> {
    let adj = c.incidence().adjacency();
    let faces = match &hit.feature {
        FaceFeature::Interior => return Ok(false),
        FaceFeature::Edge(e) => adj.faces_of_edge(e),
        FaceFeature::Vertex(v) => adj.faces_of_vertex(v),
    }
    .map_err(|_| PointError::Inconsistent)?;
    for id in &faces {
        match c.body().lookup(id) {
            Some(fid_geo_cad::EntityIx::Face(f)) if c.holds(f) => {}
            Some(fid_geo_cad::EntityIx::Face(_)) => return Ok(true),
            _ => return Err(PointError::Inconsistent),
        }
    }
    Ok(false)
}

fn pairs(list: &[Incident]) -> Incidents {
    list.iter().map(|i| (i.normal, i.angle)).collect()
}

/// The side of `p` at its foot `hit`, with the incident faces that tell it: at an edge off its faces both depend on
/// where the point is ([`fid_geo_dist::Incid::incident_from`]).
fn cad_side(c: &FaceSetTarget<'_>, p: &V3, hit: &FaceHit) -> Result<(Side, Incidents, f64), PointError> {
    let incid = c.incidence();
    let border = touches_other_face(c, hit)?;
    let mut gap = 0.0;
    let mut ask = |h: &FaceHit| -> Result<Result<FootSide, SignUndefined>, PointError> {
        match if border {
            incid.incident_at(h).map(FootSide::Normals)
        } else {
            incid.incident_among(*p, h, &|f| c.holds(f))
        } {
            Ok(told) => {
                let (FootSide::Normals(v) | FootSide::Known { faces: v, .. }) = &told;
                gap = v.iter().fold(gap, |g, i| if i.gap_m > g { i.gap_m } else { g });
                Ok(Ok(told))
            }
            Err(Undefined::Sign { reason, .. }) => Ok(Err(reason)),
            Err(Undefined::Error(e)) => Err(PointError::Incid(e)),
        }
    };
    match ask(hit)? {
        Ok(FootSide::Known { outside, faces }) => Ok((Side::Known { outside, faces: pairs(&faces) }, Vec::new(), gap)),
        Ok(FootSide::Normals(v)) if !border => {
            let v = pairs(&v);
            Ok((weighted(&v).map_or(Side::None, Side::Normal), v, gap))
        }
        Ok(_) | Err(SignUndefined::Boundary) => {
            // The hit face's own normal at the foot: the same query for an interior foot.
            let inner = FaceHit { feature: FaceFeature::Interior, ..hit.clone() };
            let face = ask(&inner)?.ok().and_then(|told| match told {
                FootSide::Normals(v) => weighted(&pairs(&v)),
                FootSide::Known { .. } => None,
            });
            Ok((face.map_or(Side::None, Side::Border), Vec::new(), gap))
        }
        Err(_) => Ok((Side::None, Vec::new(), gap)),
    }
}

// ------------------------------------------------------------------ one point

/// The value of method `shortest` where the nominal has a side at the foot.
fn signed(d: f64, off: &V3, normal: &V3, status: SignStatus) -> DevResult {
    match status {
        SignStatus::Outside | SignStatus::OnSurface => DevResult::Valid(d),
        SignStatus::Inside => DevResult::Valid(-d),
        // The foot is within rounding of a border.
        SignStatus::Undefined(SignUndefined::Boundary) => DevResult::Valid(d),
        SignStatus::Undecidable if d <= UNSURE_MAX_M => DevResult::Valid(if dot(off, normal) < 0.0 { -d } else { d }),
        SignStatus::Undecidable | SignStatus::Undefined(_) => DevResult::NoMatch(NoMatchReason::NoSide),
    }
}

/// A result with the outward normal at the foot, where there is one.
type AtFoot = (DevResult, Option<V3>);

/// The result at a foot. `sign` gives the GEO.DIST.SIGN status; only method `shortest` asks
/// for it, and only where the nominal has a side.
fn at_foot(
    p: &V3,
    normal: Option<&V3>,
    foot: &Foot,
    params: &DevParams,
    sign: impl FnOnce() -> Result<SignStatus, PointError>,
) -> Result<AtFoot, PointError> {
    // Whether the point's own normal is within the angle of `n_f`.
    let agrees = |n_f: &V3| -> Result<bool, PointError> {
        let Some(n) = normal else { return Ok(true) };
        // The type of the point set allows a small error of the length, the angle must not.
        let n = unit(n).ok_or(PointError::Inconsistent)?;
        let c = fid_num::f::total_clamp(dot(&n, n_f), -1.0, 1.0).map_err(|_| PointError::Inconsistent)?;
        Ok(fid_num::f::acos(c).map_err(|_| PointError::Inconsistent)? <= params.max_angle)
    };
    let (n_f, border) = match &foot.side {
        Side::Normal(n) => (n, false),
        Side::Border(n) => (n, true),
        Side::Known { .. } if params.method == Method::Normal => {
            return Ok((DevResult::NoMatch(NoMatchReason::NoSide), None))
        }
        Side::Known { outside, faces } => {
            let mut any = false;
            for (n, _) in faces {
                any |= agrees(n)?;
            }
            let d = if *outside { foot.distance } else { 0.0 - foot.distance };
            return Ok((if any { DevResult::Valid(d) } else { DevResult::NoMatch(NoMatchReason::Angle) }, None));
        }
        Side::None => return Ok((DevResult::NoMatch(NoMatchReason::NoSide), None)),
    };
    if border && params.method == Method::Normal {
        return Ok((DevResult::NoMatch(NoMatchReason::OffEdge), Some(*n_f)));
    }
    if !agrees(n_f)? {
        return Ok((DevResult::NoMatch(NoMatchReason::Angle), Some(*n_f)));
    }
    let off = sub(p, &foot.point);
    let result = match params.method {
        Method::Normal => DevResult::Valid(dot(&off, n_f)),
        Method::Shortest if border => DevResult::Valid(foot.distance),
        Method::Shortest => signed(foot.distance, &off, n_f, sign()?),
    };
    Ok((result, Some(*n_f)))
}

fn evaluate(
    p: &V3,
    normal: Option<&V3>,
    nominal: &NominalRef<'_, '_>,
    params: &DevParams,
) -> Result<Judged, PointError> {
    evaluate_at(p, normal, nominal, params).map(|(result, _, gap_m)| (result, gap_m))
}

/// [`evaluate`] with the outward normal at the foot, where there is one.
fn evaluate_at(
    p: &V3,
    normal: Option<&V3>,
    nominal: &NominalRef<'_, '_>,
    params: &DevParams,
) -> Result<(DevResult, Option<V3>, f64), PointError> {
    let beyond = (DevResult::NoMatch(NoMatchReason::BeyondDistance), None, 0.0);
    let not_judged = |why| (DevResult::NoMatch(NoMatchReason::NotJudged(why)), None, 0.0);
    let mut gap_m = 0.0;
    let (result, n_f) = match nominal {
        NominalRef::OrientedCloud(c) => c.compare(p, normal, params)?,
        NominalRef::PlanarCurve(c) => c.compare(p, normal, params)?,
        NominalRef::Mesh(t) | NominalRef::ActualMesh(t) => {
            let query = MeshQuery { max_distance: Some(params.max_distance), subset: None };
            let hit = match t.target().closest(*p, &query).map_err(PointError::Dist)? {
                MeshProjection::NoHit => return Ok(beyond),
                MeshProjection::Hit(h) => h,
            };
            let mut side = mesh_side(t, &hit)?;
            // An open actual is oriented by triangle winding, including the
            // boundary. A solid inside/outside classifier has no side there.
            let mut boundary_sign = None;
            if let (NominalRef::ActualMesh(_), Side::Border(n)) = (nominal, &side) {
                let off = sub(p, &hit.foot);
                let height = dot(&off, n);
                boundary_sign = Some(if height < 0. { SignStatus::Inside } else { SignStatus::Outside });
                let beside = sub(&off, &n.map(|x| height * x));
                // Beyond the rim there is nothing to compare with, and the plane of the last triangle says nothing.
                if params.method == Method::Shortest || dot(&beside, &beside) <= UNSURE_MAX_M * UNSURE_MAX_M {
                    side = Side::Normal(*n);
                }
            }
            let foot = Foot { point: hit.foot, distance: hit.dist, side };
            at_foot(p, normal, &foot, params, || match boundary_sign {
                Some(sign) => Ok(sign),
                None => t.signed(*p, &hit).map(|s| s.status).map_err(PointError::Sign),
            })?
        }
        NominalRef::Cad(c) => {
            let opts = ProjectionOptions { max_distance: Some(params.max_distance), ..ProjectionOptions::default() };
            let (_, hit) = match c.closest(*p, &opts) {
                Ok(Some(x)) => x,
                Ok(None) => return Ok(beyond),
                Err(e) => return e.of_the_point().map(not_judged).ok_or(PointError::Body(e)),
            };
            let (side, list, gap) = match cad_side(c, p, &hit) {
                Ok(found) => found,
                Err(e) => return e.of_the_point().map(not_judged).ok_or(e),
            };
            gap_m = gap;
            let foot = Foot { point: hit.foot, distance: hit.distance, side };
            at_foot(p, normal, &foot, params, || {
                cad_sign(*p, hit.foot, FOOT_ERROR_M, &list).map(|s| s.status).map_err(PointError::Sign)
            })?
        }
    };
    let result = match result {
        DevResult::Valid(v) if !v.is_finite() => return Err(PointError::NonFinite),
        DevResult::Valid(0.0) => DevResult::Valid(0.0),
        r => r,
    };
    Ok((result, n_f, gap_m))
}

fn in_range(p: &V3) -> bool {
    p.iter().all(|x| (-COORD_LIMIT..=COORD_LIMIT).contains(x))
}

/// The signed deviation of one actual point. `point` is in the nominal's frame; `normal`, when
/// the point has one, is a unit vector (GEO.TYPES.POINTS) pointing out of the material.
///
/// # Errors
///
/// `scan.cmp.invalid_parameter` for parameters out of their domain, `scan.cmp.non_finite`,
/// `scan.cmp.query_out_of_range` and `scan.cmp.invalid_normal` for the point, and
/// `scan.cmp.projection_failed` when the nominal cannot be projected onto.
pub fn deviation(
    point: [f64; 3],
    normal: Option<[f64; 3]>,
    nominal: NominalRef<'_, '_>,
    params: &DevParams,
) -> Result<DevResult, DevError> {
    params.check()?;
    check_point(point, normal)?;
    evaluate(&point, normal.as_ref(), &nominal, params).map(|r| r.0).map_err(|error| DevError::of_point(0, error))
}

/// [`deviation`] of a point without a normal, and the outward unit normal of the nominal at the closest place to it,
/// where there is one: the direction that a positive deviation goes in.
///
/// # Errors
///
/// As [`deviation`].
pub fn deviation_and_normal(
    point: [f64; 3],
    nominal: NominalRef<'_, '_>,
    params: &DevParams,
) -> Result<(DevResult, Option<[f64; 3]>), DevError> {
    params.check()?;
    check_point(point, None)?;
    let (result, normal, _) =
        evaluate_at(&point, None, &nominal, params).map_err(|error| DevError::of_point(0, error))?;
    Ok((result, normal))
}

fn check_point(point: V3, normal: Option<V3>) -> Result<(), DevError> {
    if !point.iter().all(|x| x.is_finite()) {
        return Err(DevError::NonFinite { index: 0 });
    }
    if !in_range(&point) {
        return Err(DevError::QueryOutOfRange { index: 0 });
    }
    if normal.is_some_and(|n| !is_unit_normal(n)) {
        return Err(DevError::InvalidNormal);
    }
    Ok(())
}

/// The parameter, nearest to zero, at which the line `point + t direction` meets the mesh within `reach`.
fn line_to_mesh(point: V3, direction: V3, mesh: &SignTarget<'_>, reach: f64) -> Result<Option<f64>, DevError> {
    let failed = |_| DevError::of_point(0, PointError::Inconsistent);
    let inconsistent = || DevError::of_point(0, PointError::Inconsistent);
    let target = mesh.target();
    let shear = RayShear::new(direction).ok_or_else(inconsistent)?;
    let mut best: Option<f64> = None;
    for t in target.bvh().ray(point, direction, 0.0 - reach, reach).map_err(failed)? {
        let tri = target.mesh().triangle(t).ok_or_else(inconsistent)?;
        let mut corners = [[0.0; 3]; 3];
        for (c, v) in corners.iter_mut().zip(tri) {
            *c = target.mesh().vertex(v).ok_or_else(inconsistent)?;
        }
        if let Some(s) = shear.hit(point, corners) {
            if s.abs() <= reach && best.is_none_or(|b| s.abs() < b.abs()) {
                best = Some(s);
            }
        }
    }
    Ok(best)
}

/// The least cosine between a nominal direction and an actual normal: about 84 degrees [unverified: a
/// choice of this program].
const EDGE_ON: f64 = 0.1;

/// How far an actual surface lies from one nominal point, as a vector: the primitive with the two
/// surfaces exchanged. With `f` the closest point of `actual` and `n_f` its outward normal there, it
/// goes from the point along `direction`, the outward nominal one, to the plane through `f` with normal
/// `n_f`: its component along `direction` is `((f - point) . n_f) / (direction . n_f)`, positive where
/// there is material outside the nominal. (Its length along `n_f` alone would be too small wherever the
/// actual surface is tilted.) `direction` is tested against `n_f` with the angle of `params`, whose
/// method must be `normal`; a surface within six degrees of edge-on is never a match.
///
/// On a mesh the end of that vector is where the line really meets the surface, nearest to the point and
/// within `max_distance`: the plane at the foot is only a guess of it where the surface bends. When the
/// line meets nothing there is no match.
///
/// Only data at the point counts. On the border of an open mesh there is no match
/// ([`NoMatchReason::OffEdge`]): beside a rim or over a hole the extended plane of the last triangle says
/// nothing. A cloud has no border; there the point must not be further beside its nearest neighbour than
/// that neighbour is from its own fourth [unverified on real scans].
///
/// # Errors
///
/// As [`deviation`].
pub fn deviation_vector(
    point: [f64; 3],
    direction: [f64; 3],
    actual: NominalRef<'_, '_>,
    params: &DevParams,
) -> Result<Result<[f64; 3], NoMatchReason>, DevError> {
    params.check()?;
    if params.method != Method::Normal {
        return Err(DevError::InvalidParameter { name: "method" });
    }
    check_point(point, Some(direction))?;
    // A point exactly above the rim of an actual has a deviation; the value of a place needs more around it.
    let actual = match actual {
        NominalRef::ActualMesh(m) => NominalRef::Mesh(m),
        other => other,
    };
    let (value, side, _) =
        evaluate_at(&point, Some(&direction), &actual, params).map_err(|error| DevError::of_point(0, error))?;
    let at = (value, side);
    match at {
        (DevResult::Valid(v), Some(n)) => {
            let facing = (n[0] * direction[0] + n[1] * direction[1]) + n[2] * direction[2];
            if facing.abs() < EDGE_ON {
                return Ok(Err(NoMatchReason::Angle));
            }
            let along = match &actual {
                NominalRef::Mesh(m) => match line_to_mesh(point, direction, m, params.max_distance)? {
                    Some(t) => t,
                    None => return Ok(Err(NoMatchReason::OffEdge)),
                },
                _ => 0.0 - v / facing,
            };
            Ok(Ok(direction.map(|x| along * x)))
        }
        (DevResult::NoMatch(why), _) => Ok(Err(why)),
        _ => Err(DevError::of_point(0, PointError::Inconsistent)),
    }
}

// ------------------------------------------------------------------ batch

/// The batch form: one result per point of `points`, in index order, in a [`FieldBuilder`].
pub(crate) fn deviation_batch(
    points: &PointSet,
    nominal: NominalRef<'_, '_>,
    provenance: FieldProvenance,
    config: &BatchConfig,
    cancel: &AtomicBool,
) -> Result<FieldBuilder, DevError> {
    require_same_frame_ref(points.frame(), nominal.frame()).map_err(DevError::FrameMismatch)?;
    provenance.validate().map_err(DevError::Field)?;
    let params = DevParams::of(&provenance);
    params.check()?;
    if provenance.nominal_kind != nominal.kind() {
        return Err(DevError::InvalidParameter { name: "nominal_kind" });
    }
    if provenance.algorithm_id.to_string() != params.method.algorithm() {
        return Err(DevError::InvalidParameter { name: "algorithm_id" });
    }
    let n = usize::try_from(points.len()).map_err(|_| DevError::InvalidParameter { name: "points" })?;
    for i in 0..points.len() {
        match points.point(i) {
            Some(p) if in_range(&p) => {}
            Some(_) => return Err(DevError::QueryOutOfRange { index: i }),
            None => return Err(DevError::WorkerFailed),
        }
    }
    let each = |i: usize| -> Result<Judged, PointError> {
        let p = points.point(i as u64).ok_or(PointError::Inconsistent)?;
        evaluate(&p, points.attributes().normal_at(i as u64).as_ref(), &nominal, &params)
    };
    let mut builder = FieldBuilder::new(n, provenance).map_err(DevError::Field)?;
    if let Some(rule) = nominal.sign_rule() {
        builder.actual(rule).map_err(DevError::Field)?;
    }
    evaluate_into(&mut builder, n, n, config, cancel, |i| i, each)?;
    Ok(builder)
}

/// The deviation field of `points` against `nominal`, computed on the CPU with the method,
/// distance and angle of `provenance`. The points' own normals, when the set has them, are
/// tested against the angle. An empty point set gives an empty field.
///
/// # Errors
///
/// Checked in this order: the frames (`geo.frame.mismatch`), the provenance with its
/// `nominal_kind` and `algorithm_id` (`scan.cmp.invalid_parameter`), every coordinate within `2^250` m
/// (`scan.cmp.query_out_of_range`), threads and block size (`scan.cmp.invalid_parameter`).
/// Then `scan.cmp.cancelled`, or `scan.cmp.projection_failed` with the lowest failing index. No
/// partial field is ever returned.
pub fn deviation_field(
    points: &PointSet,
    nominal: NominalRef<'_, '_>,
    provenance: FieldProvenance,
    config: &BatchConfig,
    cancel: &AtomicBool,
) -> Result<DeviationField, DevError> {
    deviation_batch(points, nominal, provenance, config, cancel)?.finish().map_err(DevError::Field)
}

/// Evaluates the points `0 .. n` into the places `place` gives, in parts of about a twentieth of all `compared`
/// points, and stops at the first part after which too many are without an answer ([`NOT_JUDGED_LIMIT`]): each
/// can cost as much as thousands of others. The parts depend on `compared` alone, so the outcome is the same for
/// any number of threads.
fn evaluate_into(
    builder: &mut FieldBuilder,
    n: usize,
    compared: usize,
    config: &BatchConfig,
    cancel: &AtomicBool,
    place: impl Fn(usize) -> usize,
    each: impl Fn(usize) -> Result<Judged, PointError> + Sync,
) -> Result<(), DevError> {
    let part = (compared / NOT_JUDGED_LIMIT as usize).clamp(1 << 8, 1 << 14);
    // Blocks small enough that all threads have work in a part.
    let sound = config.block.is_multiple_of(BLOCK_QUANTUM) && (1..=MAX_BLOCK).contains(&config.block);
    let fine = BatchConfig { block: if sound { BLOCK_QUANTUM } else { config.block }, ..*config };
    let mut from = 0;
    loop {
        let size = part.min(n - from);
        let at = |i: usize| place(from + i) as u64;
        let results = evaluate_batch(size, &fine, cancel, |i| each(from + i)).map_err(|e| match e {
            DevError::Point { index, error } => DevError::Point { index: at(index as usize), error },
            DevError::NonFinite { index } => DevError::NonFinite { index: at(index as usize) },
            e => e,
        })?;
        for (i, (r, gap_m)) in results.into_iter().enumerate() {
            let at = place(from + i);
            builder.set(at, r).map_err(DevError::Field)?;
            builder.loose(at, r, gap_m);
        }
        builder.enough_judged(compared as u64).map_err(DevError::Field)?;
        from += size;
        if from >= n {
            return Ok(());
        }
    }
}

fn evaluate_batch(
    n: usize,
    config: &BatchConfig,
    cancel: &AtomicBool,
    each: impl Fn(usize) -> Result<Judged, PointError> + Sync,
) -> Result<Vec<Judged>, DevError> {
    map_indexed(n, (DevResult::Excluded, 0.0), config, cancel, each).map_err(|e| match e {
        MapError::InvalidThreads { .. } => DevError::InvalidParameter { name: "threads" },
        MapError::InvalidBlockSize { .. } => DevError::InvalidParameter { name: "block" },
        MapError::AllocationFailed { bytes } => DevError::AllocationFailed { needed: bytes },
        MapError::Cancelled => DevError::Cancelled,
        MapError::Item { index, error } => DevError::of_point(index, error),
        MapError::WorkerFailed => DevError::WorkerFailed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What method `shortest` makes of every status, for a point on the inner side.
    #[test]
    fn signs() {
        let (n, off) = ([0.0, 0.0, 1.0], [0.0, 0.0, -1.0]);
        let at = |d, status| signed(d, &off, &n, status);
        let (far, near) = (2.0 * UNSURE_MAX_M, UNSURE_MAX_M);
        let no_side = DevResult::NoMatch(NoMatchReason::NoSide);
        assert_eq!(at(far, SignStatus::Outside), DevResult::Valid(far));
        assert_eq!(at(far, SignStatus::Inside), DevResult::Valid(-far));
        assert_eq!(at(0.0, SignStatus::OnSurface), DevResult::Valid(0.0));
        // Rounding could change the sign: the computed one counts for a very small distance.
        assert_eq!(at(near, SignStatus::Undecidable), DevResult::Valid(-near));
        assert_eq!(signed(near, &n, &n, SignStatus::Undecidable), DevResult::Valid(near));
        assert_eq!(at(far, SignStatus::Undecidable), no_side);
        // The limit itself is 1e-8 m.
        assert_eq!(at(0.99e-8, SignStatus::Undecidable), DevResult::Valid(-0.99e-8));
        assert_eq!(at(1.01e-8, SignStatus::Undecidable), no_side);
        assert_eq!(at(far, SignStatus::Undefined(SignUndefined::Boundary)), DevResult::Valid(far));
        for r in [
            SignUndefined::Degenerate,
            SignUndefined::NonManifold,
            SignUndefined::Misoriented,
            SignUndefined::NonManifoldVertex,
        ] {
            assert_eq!(at(near, SignStatus::Undefined(r)), no_side);
        }
    }

    /// The incident faces count with their angles: a corner where a face meets two others at
    /// half its angle.
    #[test]
    fn weights() {
        let w = weighted(&[([1.0, 0.0, 0.0], PI), ([0.0, 1.0, 0.0], PI / 2.0), ([0.0, 0.0, 1.0], PI / 2.0)]);
        let w = w.unwrap_or_default();
        let s = 6.0_f64.sqrt();
        assert!((w[0] - 2.0 / s).abs() <= 1e-15 && (w[1] - 1.0 / s).abs() <= 1e-15 && (w[2] - 1.0 / s).abs() <= 1e-15);
        assert_eq!(weighted(&[([1.0, 0.0, 0.0], PI), ([-1.0, 0.0, 0.0], PI)]), None);
    }

    #[test]
    fn unit_vectors() {
        assert_eq!(unit(&[0.0; 3]), None);
        assert_eq!(unit(&[f64::NAN, 0.0, 1.0]), None);
        assert_eq!(unit(&[0.0, f64::INFINITY, 1.0]), None);
        for k in [1.0, 1e-300, 1e300, 5e-324] {
            assert_eq!(unit(&[0.0, -k, 0.0]), Some([0.0, -1.0, 0.0]));
        }
        for k in [1e-200, 1.0, 1e200] {
            let u = unit(&[3.0 * k, 0.0, 4.0 * k]).unwrap_or_default();
            assert!((u[0] - 0.6).abs() <= 1e-15 && u[1] == 0.0 && (u[2] - 0.8).abs() <= 1e-15, "{u:?}");
        }
    }
}
