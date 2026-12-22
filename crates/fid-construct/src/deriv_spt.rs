//! Nominal surface points with their normals. Spec node `KRN.CONS.DERIV.SPT`.
//!
//! [`SurfacePoints`] is a [`Construction`] with one input, a [`Nominal`], in three variants:
//!
//! - [`SurfacePoints::uv`]: the points of a face at given surface parameters;
//! - [`SurfacePoints::project`]: the closest points of a face or a body to given locations;
//! - [`SurfacePoints::mesh`]: the same on a triangle mesh.
//!
//! Each query has its own [`Outcome`]: a [`SurfacePoint`], or the [`PointReason`] why there is none.
//! One query never changes what another one gives. Only a fault of the whole call (a number that is not
//! finite, a face that the body does not have) is an error, and then there is no result at all.
//!
//! The queries are parameters: their digest is part of the parameter digest ([`SurfacePoints::params`]),
//! and an evaluation under other parameters is refused.
//!
//! # Rules
//!
//! **Parameters.** `(u, v)` is classified against the trimmed region with the band `topo_tol` around
//! the boundary (`GEO.CAD.TOPO.TRIM`); inside and in the band is accepted. A pair outside the domain of
//! the surface is outside the face as well. A cone face that closes at its apex has no boundary there, and
//! what lies beyond the apex is outside too.
//!
//! **Projection.** `GEO.DIST.FACE` gives the closest point of the *trimmed* face. Where that point is a
//! stationary point of the distance it is the foot of the perpendicular and is returned. Where it is a
//! point of an edge or a vertex, the perpendicular meets the surface outside the trimmed region (in a
//! hole, or past the rim), so the outcome is [`PointReason::OutsideTrim`]: the point on the rim is
//! never given as if it were a foot. On a body this also holds for a location beyond a convex edge,
//! which has no perpendicular foot nearby on either face; where the edge point is itself the foot on
//! the other face, that face is used. A location on a sharp edge itself has two normals, so it has none:
//! [`PointReason::NoNormal`].
//!
//! **Several closest points.** A location on the axis of a cylinder, or halfway between two faces of a
//! body, has more than one closest point and no normal of its own: [`PointReason::NotUnique`]. That is
//! decided for one analytic face by the distance from its axis, centre or centre circle, and for two faces by
//! the difference of the distances. Either counts as nothing up to [`TIE_ULPS`] roundings of the
//! largest coordinate: which of the two closest points a computer finds nearer says nothing there.
//! Two closest points *within one NURBS face*, and two on a mesh, are not looked for: the tie rules of
//! `GEO.DIST.FACE.ONE` and `GEO.DIST.MESH` pick one.
//!
//! **Normals.** The unit normal of the exact surface at the foot, negated for a face of reversed sense
//! (`GEO.DIST.FACE.INCID`, with its rule for poles). On a mesh the normal of the triangle, or on an edge
//! or a vertex the angle-weighted pseudo-normal of `GEO.DIST.SIGN`, normalised.
//! A foot on the rim of an open mesh is [`PointReason::OutsideTrim`]; where the mesh is not a
//! consistently oriented surface there is [`PointReason::NoNormal`].
//!
//! D0, KNP-1: no FMA, no hash maps, everything in input order.
use std::fmt::Write as _;
use std::sync::Arc;

use fid_geo_cad::{classify_uv, Body, EntityIx, FaceIx, TopologyId, TrimClass, TrimError, TrimIndex, DEFAULT_TOL_M};
use fid_geo_dist::{
    cone_nappe, BodyError, DistError, FaceError, FaceFeature, FaceHit, FaceSetTarget, Feature, MeshHit, MeshProjection,
    MeshQuery, MeshTarget, ProjectionOptions, PseudoNormals, SignUndefined, TriangleSubset, Undefined as NoSign,
    FACE_TIE_WINDOW_M,
};
use fid_geo_index::PrimitiveBvh;
use fid_geo_nurbs::{AnalyticSurface, Surface, Uniqueness};
use fid_geo_types::{FrameRef, Mesh};
use fid_kci::kci::sha256_digest;
use fid_num::NumError;
use fid_types::Digest;

use crate::compound::{bad, numbers, wrong, Geometry, Kind};
use crate::contract::*;
use crate::nominal::{go_on, topology_id, Nominal, Stop};

/// The points of a face at given parameters.
pub const UV: &str = "construct.sample_surface_points.uv@1.0.0";
/// The feet of the perpendiculars onto a face or a body.
pub const PROJECT: &str = "construct.sample_surface_points.project@1.0.0";
/// The closest points of a mesh.
pub const MESH: &str = "construct.sample_surface_points.mesh@1.0.0";
/// The most queries of one call. On a NURBS face one takes some milliseconds.
pub const MAX_QUERIES: usize = 10_000;
/// The topology tolerance of a call that names none, in metres (`GEO.CAD.TOPO`).
pub const TOPO_TOL_M: f64 = DEFAULT_TOL_M;

const OP: &str = "construct.sample_surface_points";
/// Distances that differ by up to this many roundings of the largest coordinate are taken as equal.
pub const TIE_ULPS: f64 = 64.0;

/// Two feet closer together than this are the same point, seen from two faces that share an edge.
const SAME_FOOT_M: f64 = 1e-9;
/// The most by which a component of two unit normals of a smooth surface may differ.
const SAME_NORMAL: f64 = 1e-9;
/// The names under which the digest of the queries stands in the parameters, 48 bits each.
const DIGEST_WORDS: [&str; 6] = ["queries_0", "queries_1", "queries_2", "queries_3", "queries_4", "queries_5"];

type V3 = [f64; 3];

/// A point of a nominal surface with its outward normal.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfacePoint {
    /// The point, metres.
    pub c: V3,
    /// The outward unit normal.
    pub n: V3,
    /// The face, for a CAD nominal.
    pub face: Option<TopologyId>,
    /// The surface parameters on it.
    pub uv: Option<[f64; 2]>,
    /// The triangle, for a mesh.
    pub triangle: Option<u64>,
}

/// Why one query has no surface point.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum PointReason {
    /// The parameters, or the foot of the perpendicular, are outside the trimmed region.
    OutsideTrim,
    /// Nothing within the maximum distance.
    NoProjection,
    /// Several points are equally close.
    NotUnique,
    /// There is a point, but the surface has no normal there.
    NoNormal,
    /// The computation did not succeed; the code says which step.
    NotComputed(String),
}

impl PointReason {
    fn failed(code: &str) -> PointReason {
        PointReason::NotComputed(code.to_string())
    }

    /// The stable wire string.
    pub fn as_str(&self) -> &'static str {
        match self {
            PointReason::OutsideTrim => "outside_trim",
            PointReason::NoProjection => "no_projection",
            PointReason::NotUnique => "not_unique",
            PointReason::NoNormal => "no_normal",
            PointReason::NotComputed(_) => "not_computed",
        }
    }

    /// What went wrong, for [`PointReason::NotComputed`].
    pub fn detail(&self) -> Option<&str> {
        match self {
            PointReason::NotComputed(code) => Some(code),
            _ => None,
        }
    }
}

/// What one query gives.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The surface point.
    Point(SurfacePoint),
    /// There is none.
    Undefined {
        /// Why.
        reason: PointReason,
        /// The position of the query in the call.
        index: usize,
    },
}

/// One outcome for each query, in the order of the queries.
#[derive(Debug, Clone, PartialEq)]
pub struct Points(pub Vec<Outcome>);

impl Points {
    /// The output digest of a construction with this result.
    pub fn digest(&self) -> Digest {
        ConstructedElement::compound(Geometry::SurfacePoints(self.clone())).digest()
    }

    pub(crate) fn encode(&self, out: &mut String) {
        let _ = write!(out, "{}:", self.0.len());
        for o in &self.0 {
            match o {
                Outcome::Undefined { reason, index } => {
                    let _ = write!(out, "u{}:{};", index, reason.as_str());
                    if let Some(code) = reason.detail() {
                        let _ = write!(out, "{}:{code};", code.len());
                    }
                }
                Outcome::Point(p) => {
                    out.push('p');
                    numbers(out, &p.c);
                    numbers(out, &p.n);
                    if let Some(id) = &p.face {
                        out.push('f');
                        topology_id(out, id);
                    }
                    if let Some(uv) = &p.uv {
                        out.push('u');
                        numbers(out, uv);
                    }
                    if let Some(t) = p.triangle {
                        let _ = write!(out, "t{t};");
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Queries {
    Uv(Vec<[f64; 2]>),
    At(Vec<V3>),
    OnMesh(Vec<V3>),
}

/// The construction. Built from the element that holds the nominal geometry and the queries.
#[derive(Debug, Clone)]
pub struct SurfacePoints {
    declared: Declared,
    params: ConstructParams,
    queries: Queries,
    tol: f64,
    max: Option<f64>,
    stop: Option<Stop>,
}

/// The queries as numbers without a negative zero, or the first that is not finite.
fn finite<const N: usize>(list: &[[f64; N]]) -> Result<Vec<[f64; N]>, ConstructError> {
    if list.is_empty() || list.len() > MAX_QUERIES {
        return Err(bad("queries"));
    }
    for (index, q) in list.iter().enumerate() {
        for x in q {
            if x.is_nan() {
                return Err(NumError::NotANumber { op: OP, index: Some(index) }.into());
            }
            if x.is_infinite() {
                return Err(NumError::Infinite { op: OP, index: Some(index) }.into());
            }
        }
    }
    Ok(list.iter().map(|q| q.map(|x| x + 0.0)).collect())
}

/// The general thresholds (none), and the digest of the numbers in six named counts.
fn params_of<const N: usize>(list: &[[f64; N]]) -> Result<ConstructParams, ConstructError> {
    let mut bytes = Vec::with_capacity(list.len().saturating_mul(8 * N).saturating_add(8));
    bytes.extend((list.len() as u64).to_le_bytes());
    for q in list {
        for x in q {
            bytes.extend(x.to_bits().to_le_bytes());
        }
    }
    let digest = sha256_digest(&bytes).to_string();
    let hex = digest.rsplit(':').next().unwrap_or_default();
    let mut p = ConstructParams::new(0.0, 0.0)?;
    for (k, name) in DIGEST_WORDS.into_iter().enumerate() {
        let end = if 12 * k + 12 < hex.len() { 12 * k + 12 } else { hex.len() };
        let word = hex.get(12 * k..end).and_then(|h| u64::from_str_radix(h, 16).ok()).ok_or_else(|| bad("queries"))?;
        // At most 48 bits, so the number is exact.
        p = p.with(name, QuantityKind::Count, word as f64)?;
    }
    Ok(p)
}

impl SurfacePoints {
    fn new<const N: usize>(
        algorithm: &str,
        nominal: ElementId,
        list: Vec<[f64; N]>,
        tol: Option<f64>,
        max: Option<f64>,
        queries: fn(Vec<[f64; N]>) -> Queries,
    ) -> Result<Self, ConstructError> {
        let mut params = params_of(&list)?;
        if let Some(tol) = tol {
            if !(tol.is_finite() && tol > 0.0) {
                return Err(bad("topo_tol"));
            }
            params = params.with("topo_tol", QuantityKind::Length, tol)?;
        }
        if let Some(max) = max {
            if !(max.is_finite() && max >= 0.0) {
                return Err(bad("max_distance"));
            }
            params = params.with("max_distance", QuantityKind::Length, max)?;
        }
        let declared =
            Declared::new(ConstructAlgorithmId::parse(algorithm)?, &[ElementRef::new(nominal, Role::new("nominal")?)])?;
        Ok(SurfacePoints { declared, params, queries: queries(list), tol: tol.unwrap_or(TOPO_TOL_M), max, stop: None })
    }

    /// The points of a face at the parameters `uv`, with the band `topo_tol` around its boundary.
    pub fn uv(nominal: ElementId, uv: &[[f64; 2]], topo_tol: f64) -> Result<Self, ConstructError> {
        Self::new(UV, nominal, finite(uv)?, Some(topo_tol), None, Queries::Uv)
    }

    /// The feet of the perpendiculars from `locations` onto a face or a body, none farther than `max`.
    pub fn project(
        nominal: ElementId,
        locations: &[V3],
        topo_tol: f64,
        max: Option<f64>,
    ) -> Result<Self, ConstructError> {
        Self::new(PROJECT, nominal, finite(locations)?, Some(topo_tol), max, Queries::At)
    }

    /// The closest points of a mesh to `locations`, none farther than `max`.
    pub fn mesh(nominal: ElementId, locations: &[V3], max: Option<f64>) -> Result<Self, ConstructError> {
        Self::new(MESH, nominal, finite(locations)?, None, max, Queries::OnMesh)
    }

    /// The same call, given up with [`ConstructError::Cancelled`] as soon as `stop` says so. It is asked
    /// before each query and is no part of the declaration: it decides whether there is a result, never
    /// which one.
    pub fn until(mut self, stop: Arc<dyn Fn() -> bool + Send + Sync>) -> Self {
        self.stop = Some(Stop(stop));
        self
    }

    /// The parameters of this call: the only ones that it runs under.
    pub fn params(&self) -> &ConstructParams {
        &self.params
    }
}

impl Construction for SurfacePoints {
    fn declare(&self, p: &ConstructParams) -> DependencyDecl {
        DependencyDecl::new(&self.declared, p)
    }

    fn evaluate(&self, input: &Inputs<'_>, p: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        if *p != self.params {
            return Err(bad("queries"));
        }
        let (_, geom) = input.iter().next().ok_or_else(|| bad("nominal"))?;
        let nominal = Nominal::of(geom).ok_or_else(|| wrong(Kind::Nominal, geom.kind(), 0))?;
        let go = || go_on(self.stop.as_ref());
        let list = match (&self.queries, nominal) {
            (Queries::Uv(q), Nominal::Face { body, face }) => at_uv(body, face, q, self.tol, &go)?,
            (Queries::At(q), Nominal::Face { body, face }) => {
                projected(body, vec![face_ix(body, face)?], q, self.tol, self.max, &go)?
            }
            (Queries::At(q), Nominal::Body(body)) => {
                let all = body.faces().iter().map(|f| face_ix(body, f.id())).collect::<Result<Vec<_>, _>>()?;
                projected(body, all, q, self.tol, self.max, &go)?
            }
            (Queries::OnMesh(q), Nominal::Mesh(mesh)) => on_mesh(mesh, q, self.max, &go)?,
            _ => return Err(bad("variant")),
        };
        let list = list
            .into_iter()
            .enumerate()
            .map(|(index, r)| match r {
                Ok(mut p) => {
                    for x in p.c.iter_mut().chain(&mut p.n).chain(p.uv.iter_mut().flatten()) {
                        *x += 0.0;
                    }
                    Outcome::Point(p)
                }
                Err(reason) => Outcome::Undefined { reason, index },
            })
            .collect();
        Ok(ConstructedElement::compound(Geometry::SurfacePoints(Points(list))))
    }
}

type One = Result<SurfacePoint, PointReason>;

/// The outcome of one query: a point, a reason of its own, or a fault of the whole call.
enum Fault {
    Point(PointReason),
    Call(ConstructError),
}

impl From<PointReason> for Fault {
    fn from(r: PointReason) -> Fault {
        Fault::Point(r)
    }
}

fn settle(r: Result<SurfacePoint, Fault>) -> Result<One, ConstructError> {
    match r {
        Ok(p) => Ok(Ok(p)),
        Err(Fault::Point(reason)) => Ok(Err(reason)),
        Err(Fault::Call(e)) => Err(e),
    }
}

pub(crate) fn face_ix(body: &Body, id: &TopologyId) -> Result<FaceIx, ConstructError> {
    match body.lookup(id) {
        Some(EntityIx::Face(f)) => Ok(f),
        _ => Err(ConstructError::Undefined { reason: UndefinedReason::UnknownFace }),
    }
}

/// A fault of a body or face query. What concerns the call as a whole ends it; the rest is that of the
/// one query, with the code of the step.
fn body_fault(e: BodyError) -> Fault {
    let code = match &e {
        BodyError::QueryOutOfRange => return Fault::Call(bad("queries")),
        BodyError::UnknownFace => {
            return Fault::Call(ConstructError::Undefined { reason: UndefinedReason::UnknownFace })
        }
        BodyError::BadTolerance => return Fault::Call(bad("topo_tol")),
        BodyError::InvalidMaxDistance => return Fault::Call(bad("max_distance")),
        BodyError::Face { error, .. } => match error.as_ref() {
            FaceError::NonConvergence { .. } => "NonConvergence",
            other => other.code(),
        },
        BodyError::Trim { error, .. } => error.code(),
        BodyError::Incid(error) => error.code(),
        other => other.code(),
    };
    Fault::Point(PointReason::failed(code))
}

fn prepared<'b>(body: &'b Body, faces: &[FaceIx], tol: f64) -> Result<FaceSetTarget<'b>, ConstructError> {
    // The nominal and the queries are in the same coordinates, so the frame only has to be the same.
    FaceSetTarget::with_tolerance(body, FrameRef::from_bytes([0; 16]), faces, tol).map_err(|e| match body_fault(e) {
        Fault::Call(e) => e,
        Fault::Point(_) => ConstructError::Undefined { reason: UndefinedReason::NotSupported },
    })
}

/// The outward normal at a foot inside the face, or `None` where the surface has none.
fn normal(set: &FaceSetTarget<'_>, hit: &FaceHit) -> Result<V3, PointReason> {
    let list = match set.incidence().incident_at(hit) {
        Ok(list) => list,
        Err(NoSign::Sign { .. }) => return Err(PointReason::NoNormal),
        Err(NoSign::Error(e)) => return Err(PointReason::failed(e.code())),
    };
    agreed(&list.iter().map(|i| i.normal).collect::<Vec<_>>())
}

/// The first of several normals at one point if they are the same: on a seam or an edge where the
/// surface is smooth they are, on a crease they are not.
fn agreed(list: &[V3]) -> Result<V3, PointReason> {
    let first = *list.first().ok_or(PointReason::NoNormal)?;
    if list.iter().all(|n| n.iter().zip(&first).all(|(a, b)| (a - b).abs() <= SAME_NORMAL)) {
        Ok(first)
    } else {
        Err(PointReason::NoNormal)
    }
}

fn at_uv(
    body: &Body,
    id: &TopologyId,
    list: &[[f64; 2]],
    tol: f64,
    go: &dyn Fn() -> Result<(), ConstructError>,
) -> Result<Vec<One>, ConstructError> {
    let ix = face_ix(body, id)?;
    let set = prepared(body, &[ix], tol)?;
    let face = body.face(ix).ok_or_else(|| bad("face"))?;
    let surface: &dyn Surface = match (face.surface().as_analytic(), face.surface().as_nurbs()) {
        (Some(s), _) => s,
        (None, Some(s)) => s,
        (None, None) => return Err(ConstructError::Undefined { reason: UndefinedReason::NotSupported }),
    };
    let trim = TrimIndex::build(body, set.incidence().pcurves(), ix);
    // The side of the apex on which a cone face lies, and the parameter of the apex.
    let nappe = match (face.surface().as_analytic(), &trim) {
        (Some(AnalyticSurface::Cone(c)), Ok(t)) => cone_nappe(t, c.radius(), c.half_angle()),
        _ => None,
    };
    let one = |&uv: &[f64; 2]| -> One {
        if let Some((apex, side)) = nappe {
            let beyond = (apex - uv[1]) * side;
            if beyond > tol {
                return Err(PointReason::OutsideTrim);
            }
            if beyond >= 0.0 {
                return Err(PointReason::NoNormal);
            }
        }
        let trim = trim.as_ref().map_err(|e| PointReason::failed(e.code()))?;
        match classify_uv(trim, uv[0], uv[1], tol) {
            Ok(TrimClass::Inside | TrimClass::OnBoundary) => {}
            Ok(TrimClass::Outside) | Err(TrimError::OutsideDomain { .. }) => return Err(PointReason::OutsideTrim),
            Err(e) => return Err(PointReason::failed(e.code())),
        }
        let c = surface.eval(uv[0], uv[1], 0).map_err(|e| PointReason::failed(e.code()))?.p;
        let hit = FaceHit { foot: c, distance: 0.0, face: id.clone(), uv, feature: FaceFeature::Interior };
        Ok(SurfacePoint { c, n: normal(&set, &hit)?, face: Some(id.clone()), uv: Some(uv), triangle: None })
    };
    list.iter().map(|uv| go().map(|()| one(uv))).collect()
}

/// The largest absolute coordinate.
fn size(p: V3) -> f64 {
    p.iter().fold(0.0, |m: f64, x| if x.abs() > m { x.abs() } else { m })
}

/// Whether `p` is on the axis of the surface, or at its centre or on its centre circle, so that it has a
/// whole ring of closest points; `window` is the distance that counts as nothing.
fn amid(s: &AnalyticSurface, p: V3, window: f64) -> bool {
    let (place, ring) = match s {
        AnalyticSurface::Plane(_) => return false,
        AnalyticSurface::Sphere(s) => return dist(p, s.placement().origin()) <= window,
        AnalyticSurface::Cylinder(s) => (s.placement(), None),
        AnalyticSurface::Cone(s) => (s.placement(), None),
        AnalyticSurface::Torus(s) => (s.placement(), Some(s.radii().0)),
    };
    let (o, a) = (place.origin(), place.axis());
    let d = [p[0] - o[0], p[1] - o[1], p[2] - o[2]];
    let along = (d[0] * a[0] + d[1] * a[1]) + d[2] * a[2];
    let rho = dist(d, a.map(|x| x * along));
    rho <= window || ring.is_some_and(|r| dist([rho - r, along, 0.0], [0.0; 3]) <= window)
}

fn dist(a: V3, b: V3) -> f64 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    fid_num::f::sqrt((d[0] * d[0] + d[1] * d[1]) + d[2] * d[2]).unwrap_or(f64::INFINITY)
}

/// The search over the faces of a set, with the set of all faces but one kept for the next query.
struct Search<'b> {
    body: &'b Body,
    set: FaceSetTarget<'b>,
    faces: Vec<FaceIx>,
    others: Option<(FaceIx, Vec<u64>)>,
}

impl Search<'_> {
    /// The closest point to `p` on the faces `allowed` (all, if `None`) within `max`.
    fn closest(&self, p: V3, max: Option<f64>, allowed: Option<&[u64]>) -> Result<Option<(FaceIx, FaceHit)>, Fault> {
        let subset = allowed
            .map(|ids| TriangleSubset::new(ids, self.body.faces().len() as u64))
            .transpose()
            .map_err(|_| Fault::Call(bad("faces")))?;
        let options = ProjectionOptions { max_distance: max, subset: subset.as_ref(), direction: None };
        self.set.closest(p, &options).map_err(body_fault)
    }

    fn one(&mut self, p: V3, max: Option<f64>) -> Result<SurfacePoint, Fault> {
        let (ix, hit) = self.closest(p, max, None)?.ok_or(PointReason::NoProjection)?;
        let scale = (size(p) + size(hit.foot)) + hit.distance;
        let window = FACE_TIE_WINDOW_M + TIE_ULPS * f64::EPSILON * scale;
        let near = Some(hit.distance + window);
        // Every foot of a perpendicular at the closest point, one for each face that has it.
        let mut feet = Vec::new();
        if hit.feature == FaceFeature::Interior {
            feet.push((ix, hit));
        } else {
            for id in self.beside(&hit.feature)? {
                if id == ix || self.faces.binary_search(&id).is_err() {
                    continue;
                }
                if let Some((f, h)) = self.closest(p, near, Some(&[id.index() as u64]))? {
                    if h.feature == FaceFeature::Interior {
                        feet.push((f, h));
                    }
                }
            }
        }
        let Some((ix, foot)) = feet.first().map(|(ix, h)| (*ix, h.foot)) else {
            return Err(PointReason::OutsideTrim.into());
        };
        if self.faces.len() > 1 {
            if self.others.as_ref().is_none_or(|(but, _)| *but != ix) {
                let list = self.faces.iter().filter(|f| **f != ix).map(|f| f.index() as u64).collect();
                self.others = Some((ix, list));
            }
            let list = self.others.as_ref().map_or(&[][..], |(_, list)| list.as_slice());
            if let Some((f, rival)) = self.closest(p, near, Some(list))? {
                if dist(rival.foot, foot) > SAME_FOOT_M {
                    return Err(PointReason::NotUnique.into());
                }
                if rival.feature == FaceFeature::Interior {
                    feet.push((f, rival));
                }
            }
        }
        let face = self.body.face(ix).ok_or_else(|| Fault::Call(bad("face")))?;
        if let Some(s) = face.surface().as_analytic() {
            let whole = s.invert(p).map_err(|e| PointReason::failed(e.code()))?;
            if whole.uniqueness == Uniqueness::NonUnique || amid(s, p, window) {
                return Err(PointReason::NotUnique.into());
            }
        }
        let normals = feet.iter().map(|(_, h)| normal(&self.set, h)).collect::<Result<Vec<_>, _>>()?;
        // A location on a sharp edge is on both faces, and belongs to neither normal more than to the other.
        let n = agreed(&normals)?;
        let hit = feet.into_iter().next().map(|(_, h)| h).ok_or(PointReason::OutsideTrim)?;
        Ok(SurfacePoint { c: hit.foot, n, face: Some(hit.face), uv: Some(hit.uv), triangle: None })
    }

    /// The faces at the edge or vertex of a hit, in the order of their IDs.
    fn beside(&self, at: &FaceFeature) -> Result<Vec<FaceIx>, Fault> {
        let adjacency = self.set.incidence().adjacency();
        let ids = match at {
            FaceFeature::Interior => return Ok(Vec::new()),
            FaceFeature::Edge(e) => adjacency.faces_of_edge(e),
            FaceFeature::Vertex(v) => adjacency.faces_of_vertex(v),
        };
        let ids = ids.map_err(|e| PointReason::failed(e.code()))?;
        ids.iter().map(|id| face_ix(self.body, id).map_err(Fault::Call)).collect()
    }
}

fn projected(
    body: &Body,
    mut faces: Vec<FaceIx>,
    list: &[V3],
    tol: f64,
    max: Option<f64>,
    go: &dyn Fn() -> Result<(), ConstructError>,
) -> Result<Vec<One>, ConstructError> {
    faces.sort_unstable();
    if faces.is_empty() {
        return Err(ConstructError::Undefined { reason: UndefinedReason::NotSupported });
    }
    let mut search = Search { body, set: prepared(body, &faces, tol)?, faces, others: None };
    list.iter().map(|p| go().and_then(|()| settle(search.one(*p, max)))).collect()
}

fn unit(v: V3) -> Option<V3> {
    let mut big = 0.0f64;
    for x in v {
        if x.abs() > big {
            big = x.abs();
        }
    }
    if !(big > 0.0 && big.is_finite()) {
        return None;
    }
    let s = v.map(|x| x / big);
    let l = fid_num::f::sqrt((s[0] * s[0] + s[1] * s[1]) + s[2] * s[2]).ok()?;
    Some(s.map(|x| x / l))
}

fn on_mesh(
    mesh: &Arc<Mesh>,
    list: &[V3],
    max: Option<f64>,
    go: &dyn Fn() -> Result<(), ConstructError>,
) -> Result<Vec<One>, ConstructError> {
    let unsupported = ConstructError::Undefined { reason: UndefinedReason::NotSupported };
    let ids: Vec<u64> = (0..mesh.triangle_count()).collect();
    let bvh = PrimitiveBvh::build(mesh, &ids, 1).map_err(|_| unsupported)?;
    let target = MeshTarget::new(mesh, &bvh).map_err(|_| unsupported)?;
    let normals = PseudoNormals::build(mesh).map_err(|_| unsupported)?;
    let query = MeshQuery { max_distance: max, ..MeshQuery::default() };
    let one = |p: &V3| -> Result<SurfacePoint, Fault> {
        let hit = match target.closest(*p, &query) {
            Ok(MeshProjection::Hit(hit)) => hit,
            Ok(MeshProjection::NoHit) => return Err(PointReason::NoProjection.into()),
            Err(DistError::QueryOutOfRange) => return Err(Fault::Call(bad("queries"))),
            Err(e) => return Err(PointReason::failed(e.code()).into()),
        };
        let n = mesh_normal(mesh, &normals, &hit)?;
        Ok(SurfacePoint { c: hit.foot, n, face: None, uv: None, triangle: Some(hit.tri) })
    };
    list.iter().map(|p| go().and_then(|()| settle(one(p)))).collect()
}

/// The normal of the triangle, edge or vertex that the foot lies on.
fn mesh_normal(mesh: &Mesh, normals: &PseudoNormals, hit: &MeshHit) -> Result<V3, PointReason> {
    let none = || PointReason::NoNormal;
    let tri = mesh.triangle(hit.tri).ok_or_else(none)?;
    let corner = |i: u8| tri.get(usize::from(i % 3)).copied().ok_or_else(none);
    let rule = match hit.feature {
        Feature::Interior => {
            // An open or badly oriented mesh still has a normal inside a triangle, as wound.
            let at = |v: u64| mesh.vertex(v).ok_or_else(none);
            let (a, b, c) = (at(tri[0])?, at(tri[1])?, at(tri[2])?);
            let (e, f) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
            let n = [e[1] * f[2] - e[2] * f[1], e[2] * f[0] - e[0] * f[2], e[0] * f[1] - e[1] * f[0]];
            return unit(n).ok_or_else(none);
        }
        Feature::Edge(i) => &normals.edge(corner(i)?, corner(i.wrapping_add(1))?).ok_or_else(none)?.feature,
        Feature::Vertex(i) => normals.vertex(corner(i)?).ok_or_else(none)?,
    };
    match rule.status {
        Some(SignUndefined::Boundary) => return Err(PointReason::OutsideTrim),
        Some(_) => return Err(none()),
        None => {}
    }
    // Faces folded back onto each other cancel out: then only rounding is left.
    if rule.normal.iter().zip(&rule.error).all(|(n, e)| n.abs() <= *e) {
        return Err(none());
    }
    unit(rule.normal).ok_or_else(none)
}
