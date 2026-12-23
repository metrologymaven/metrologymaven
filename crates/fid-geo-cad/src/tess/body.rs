//! A whole body as one triangle mesh. Spec node `GEO.CAD.TESS.BODY`.
//!
//! [`tessellate`] samples every edge once ([`tessellate_edges`]), meshes each face from these samples
//! ([`mesh_face`]) and refines it ([`refine_face`](super::refine::refine_face)), and joins the faces at the samples that they share, so
//! the mesh of a sound closed body is closed. A face that cannot be meshed is left out and listed with its
//! reason; the others are still there.
//!
//! # Pinned rules
//!
//! 1. The tolerances are checked first: chordal in [`CHORDAL_RANGE_M`], angular in [`ANGULAR_RANGE_RAD`].
//! 2. The faces are worked on by up to `threads` threads, each taking the next face that is left. A result
//!    has the place of its face, so nothing depends on which thread made it.
//! 3. Vertices: the samples of the edges that a triangle uses, in the order of GEO.CAD.TESS.EDGE, then the
//!    inner points face by face, the two sides of a cut (GEO.CAD.TESS.FACE rule 3) as one. Faces come in ascending order of their ID, as
//!    [`TopologyId`] orders them, and the triangles of a face in the order that GEO.CAD.TESS.REFINE gives.
//! 4. The edges are sampled at [`EDGE_SHARE`] of the chordal tolerance. The triangles beside an edge are
//!    never nearer to the surface than the edge is, and with the whole tolerance for the edge nothing would
//!    be left for the rest. Between an edge and its chords lies a strip of each of its two faces that no triangle
//!    stands for. A point there is up to `h`, the error of the refined triangles, above a plane, and up to `e`
//!    beside it: the part of the edge's error that lies in the surface. On a plane that is all of it, on a
//!    cylinder nothing of that of its circles. For lines and conics `e` is measured where they are
//!    farthest from the chord, for splines it is the whole bound, and a vertex off its curve adds its distance.
//!    So a face is as far off as `sqrt(h^2 + e^2)` with the largest `e` of its edges, and that is what is
//!    reported. Where it is above the tolerance, the face is refined further to what `e` leaves, and
//!    when that does not do either it is coarse ([`ToleranceCause::Edge`] when only the edge is the cause).
//! 5. Two faces that share two points of their boundary can each have a triangle edge between these inside,
//!    and in one mesh it would be one edge with four triangles. All but the first of them, in the order of the
//!    faces, get a point of their surface on the middle and are refined once more; and all of them where the
//!    edge is a boundary of some face.
//! 6. In a face that is narrower than the chordal tolerance, as a ring with a thin wall, the chords of its two
//!    sides cross. When a face fails with a reason that this can have, its edges are sampled up to [`FINER`]
//!    times more closely, each time at a sixteenth of the tolerance before, until it has a mesh. When any
//!    face gets one, the whole body is meshed again with these edges, because the faces beside them share them.
//! 7. The flag to stop is looked at between the steps, before each face and before each point of the
//!    refinement; not within the derivation of the trim curves, the sampling of the edges and the first mesh
//!    of a face.
//!
//! # Determinism (D0)
//!
//! Every face is computed by itself, and the joining is done by one thread.

use core::fmt;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::collections::BTreeMap;

use super::edge::{
    curve_point, tessellate_edges, tessellate_edges_finer, EdgeReport, EdgeTess, EdgeTessError, EdgeTessParams,
};
use super::face::{dot3, mesh_face, norm3, unit_normal, FaceFailReason, FaceMesh, FaceMeshParams, FaceNote, VertexRef};
use super::refine::{refine_until, RefineParams, ToleranceCause, DEFAULT_MAX_TRIS_FACE};
use crate::topo::model::{Body, CoedgeIx, FaceIx, Sense, TopologyId};
use crate::topo::pcurve::{derive_pcurves, hypot, larger, Pcurves, Surf, DEFAULT_TOL_M};
use fid_geo_types::{FrameRef, GeoTypeError, Mesh};

/// Chordal tolerances that are accepted, metres: a tenth of a micrometre to a decimetre.
pub const CHORDAL_RANGE_M: [f64; 2] = [1e-7, 1e-1];
/// Angular tolerances that are accepted, radians.
pub const ANGULAR_RANGE_RAD: [f64; 2] = [0.01, 1.0];
/// Triangles of a body at most: 50 million (REQ-005).
pub const MAX_TRIS_BODY: usize = 50_000_000;
/// The part of the chordal tolerance that the edges get.
pub const EDGE_SHARE: f64 = 0.5;

/// How often the edges of a face without a mesh are sampled more closely.
pub const FINER: usize = 3;
/// No edge is sampled at less than this for the sake of a narrow face, metres.
const FINEST_M: f64 = 1e-8;

/// The tolerances of a body mesh, with a bound on the triangles of one face and of all of them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TessTolerance {
    pub chordal_m: f64,
    pub angular_rad: f64,
    pub max_tris_face: usize,
    pub max_tris_body: usize,
}
impl TessTolerance {
    /// These tolerances with the bounds of the specification.
    pub fn new(chordal_m: f64, angular_rad: f64) -> TessTolerance {
        let max_tris_face = DEFAULT_MAX_TRIS_FACE;
        TessTolerance { chordal_m, angular_rad, max_tris_face, max_tris_body: MAX_TRIS_BODY }
    }
}

/// Why there is no mesh of a body.
#[derive(Debug, Clone, PartialEq)]
pub enum TessError {
    /// A tolerance is outside its range.
    BadTolerance,
    /// The mesh would have more triangles than allowed.
    TooManyTriangles { limit: usize },
    /// The caller asked to stop.
    Cancelled,
    /// The edges could not be sampled at all.
    Edges(EdgeTessError),
    /// The trim curves of the body do not belong together.
    Pcurves,
    /// The work on a face ended without a result: a fault of this program.
    Incomplete,
    /// The mesh could not be made from its triangles.
    Mesh(GeoTypeError),
}
impl TessError {
    /// Stable variant name.
    pub fn code(&self) -> &'static str {
        match self {
            TessError::BadTolerance => "BadTolerance",
            TessError::TooManyTriangles { .. } => "TooManyTriangles",
            TessError::Cancelled => "Cancelled",
            TessError::Edges(_) => "Edges",
            TessError::Pcurves => "Pcurves",
            TessError::Incomplete => "Incomplete",
            TessError::Mesh(_) => "Mesh",
        }
    }
}
impl fmt::Display for TessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TessError::TooManyTriangles { limit } => write!(f, "TooManyTriangles: more than {limit}"),
            TessError::Edges(e) => write!(f, "Edges: {e}"),
            TessError::Mesh(e) => write!(f, "Mesh: {e:?}"),
            other => f.write_str(other.code()),
        }
    }
}
impl core::error::Error for TessError {}

/// What is wrong with the mesh of a face.
#[derive(Debug, Clone, PartialEq)]
pub enum FaceProblem {
    /// It has no triangles.
    Failed(FaceFailReason),
    /// It has triangles, and these are coarser than asked for.
    Coarse { cause: ToleranceCause, achieved_chordal_m: f64, achieved_angular_rad: f64 },
}

/// A face that is missing or coarse (REQ-004).
#[derive(Debug, Clone, PartialEq)]
pub struct FaceIssue {
    pub face: TopologyId,
    pub ix: FaceIx,
    pub problem: FaceProblem,
}

/// The mesh of a body.
#[derive(Debug, Clone, PartialEq)]
pub struct Tessellation {
    pub mesh: Mesh,
    /// Of each triangle, the place of its face in [`Tessellation::faces`].
    pub face_of_triangle: Vec<u32>,
    /// The faces in the order of the mesh, the missing ones too.
    pub faces: Vec<TopologyId>,
    /// Faces without triangles, in that order.
    pub failed_faces: Vec<FaceIssue>,
    /// Faces that are coarser than asked for, in that order.
    pub coarse_faces: Vec<FaceIssue>,
    pub edge_reports: Vec<EdgeReport>,
    /// The largest errors of a triangle: chordal in metres and angular in radians.
    pub achieved_chordal_m: f64,
    pub achieved_angular_rad: f64,
}
impl Tessellation {
    /// Whether the mesh closes the body: no face is missing, and no edge is open. What is left when a
    /// shell of its own is missing can be closed as a mesh, so its facts alone do not tell.
    pub fn is_closed(&self) -> bool {
        self.failed_faces.is_empty() && self.mesh.facts().closed
    }

    /// The source face of a triangle (REQ-002).
    pub fn face(&self, triangle: u64) -> Option<&TopologyId> {
        let place = *self.face_of_triangle.get(usize::try_from(triangle).ok()?)?;
        self.faces.get(place as usize)
    }
}

/// A face that was worked on.
struct Done {
    mesh: Result<FaceMesh, FaceFailReason>,
    coarse: Option<ToleranceCause>,
    achieved: [f64; 2],
}

struct Job<'a> {
    body: &'a Body,
    pcurves: &'a Pcurves,
    edges: EdgeTess,
    faces: Vec<FaceIx>,
    face: FaceMeshParams,
    refine: RefineParams,
    next: AtomicUsize,
    triangles: AtomicUsize,
    max_tris_body: usize,
    cancel: &'a AtomicBool,
}
impl Job<'_> {
    /// The largest distance of an edge of the face from its chords within the surface (rule 4).
    fn beside(&self, mesh: &FaceMesh) -> f64 {
        let Some(face) = self.body.face(mesh.face_ix()) else { return f64::INFINITY };
        let surface = Surf::of(face.surface());
        let coedges = face.loops().iter().filter_map(|&l| self.body.r#loop(l)).flat_map(|l| l.coedges());
        let mut most = 0.0;
        for &c in coedges {
            let of = |c: CoedgeIx| {
                let co = self.body.coedge(c)?;
                let edge = self.body.edge(co.edge())?;
                Some((co.sense(), edge, self.edges.edges.get(co.edge().index())?, self.edges.coedges.get(c.index())?))
            };
            let Some((sense, edge, samples, own)) = of(c) else { return f64::INFINITY };
            let Some(curve) = edge.curve() else {
                // The pole of a sphere is an edge without a length.
                most = if edge.start() == edge.end() { most } else { f64::INFINITY };
                continue;
            };
            let conic = curve.as_analytic().is_some();
            for (k, (&error, t)) in samples.segment_m.iter().zip(samples.t.windows(2)).enumerate() {
                let measured = || {
                    let &[t0, t1] = t else { return None };
                    let uv = own.uv.as_ref().ok()?;
                    let first = if sense == Sense::Same { k } else { samples.segment_m.len().checked_sub(k + 1)? };
                    let (a, b) = (*uv.get(first)?, *uv.get(first + 1)?);
                    let middle = [0.5 * a[0] + 0.5 * b[0], 0.5 * a[1] + 0.5 * b[1]];
                    let n = unit_normal(surface?, middle, mesh.metric())?;
                    let [p, q, m] = [t0, t1, 0.5 * (t0 + t1)].map(|t| curve_point(curve, t));
                    let (p, q, m) = (p?, q?, m?);
                    let off = core::array::from_fn(|i| m[i] - (0.5 * p[i] + 0.5 * q[i]));
                    let up = dot3(off, n);
                    let along = norm3([off[0] - up * n[0], off[1] - up * n[1], off[2] - up * n[2]])?;
                    // On an ellipse the middle is beside that of the chord, too.
                    let far = norm3(off)?;
                    Some(if far > 0.0 { error * (along / far) } else { error })
                };
                let within = if conic { measured().unwrap_or(error) } else { error };
                most = larger(most, within + samples.vertex_gap_m);
            }
        }
        most
    }

    fn is_over(&self) -> bool {
        self.cancel.load(Ordering::Relaxed) || self.triangles.load(Ordering::Relaxed) > self.max_tris_body
    }

    fn one(&self, face: FaceIx) -> Done {
        let mut mesh = match mesh_face(self.body, self.pcurves, &self.edges, face, &self.face) {
            Ok(mesh) => mesh,
            Err(e) => return Done { mesh: Err(e.reason), coarse: None, achieved: [0.0; 2] },
        };
        let (achieved, coarse) = self.refined(&mut mesh, &[]);
        // What the seeds alone could not do has to be done now (GEO.CAD.TESS.FACE rule 9).
        let left = mesh.notes().iter().find_map(|n| match n {
            FaceNote::LeftToRefine { limit_m } => Some(*limit_m),
            _ => None,
        });
        if let Some(limit_m) = left.filter(|l| achieved[0].is_nan() || achieved[0] > *l) {
            let reason = FaceFailReason::FarFromSurface { deviation_m: achieved[0], limit_m };
            return Done { mesh: Err(reason), coarse: None, achieved: [0.0; 2] };
        }
        if left.is_some() && (achieved[1].is_nan() || achieved[1] >= core::f64::consts::FRAC_PI_2) {
            return Done { mesh: Err(FaceFailReason::OrientationMismatch), coarse: None, achieved: [0.0; 2] };
        }
        self.triangles.fetch_add(mesh.tris().len(), Ordering::Relaxed);
        Done { mesh: Ok(mesh), coarse, achieved }
    }

    fn refined(&self, mesh: &mut FaceMesh, split: &[[u64; 2]]) -> ([f64; 2], Option<ToleranceCause>) {
        let beside = self.beside(mesh);
        let stop = || self.cancel.load(Ordering::Relaxed);
        let mut run = |chordal_m: f64, split: &[[u64; 2]]| match refine_until(
            mesh,
            self.body,
            RefineParams { chordal_m, ..self.refine },
            split,
            &stop,
        ) {
            Ok(report) => (report, None),
            Err(e) => (e.report, Some(e.cause)),
        };
        // Rule 4.
        let t = self.refine.chordal_m;
        let (mut report, mut coarse) = run(t, split);
        let total = |h: f64| if beside > 0.0 { hypot(h, beside).unwrap_or(f64::INFINITY) } else { h };
        let left = 1.0 - (beside / t) * (beside / t);
        if total(report.achieved_chordal_m) > t && report.achieved_chordal_m <= t && left > 0.0 {
            let left = fid_num::f::sqrt(left).unwrap_or(0.0);
            (report, coarse) = run(t * left * (1.0 - 1e-12), &[]);
        }
        let chordal = total(report.achieved_chordal_m);
        let coarse = coarse.or((chordal > t).then_some(ToleranceCause::Edge));
        ([chordal, report.achieved_angular_rad], coarse)
    }

    /// Splits the inner edges that lie on one another in the body mesh (rule 5).
    fn part(&self, done: &mut [(usize, Done)]) {
        let split = doubles(done);
        for ((_, d), split) in done.iter_mut().zip(split).filter(|(_, split)| !split.is_empty()) {
            if self.is_over() {
                return;
            }
            let Ok(mesh) = &mut d.mesh else { continue };
            let before = mesh.tris().len();
            (d.achieved, d.coarse) = self.refined(mesh, &split);
            self.triangles.fetch_add(mesh.tris().len().saturating_sub(before), Ordering::Relaxed);
        }
    }

    /// Works on the faces that are left. Gives each result with the place of its face.
    fn work(&self) -> Vec<(usize, Done)> {
        let mut out = Vec::new();
        while !self.is_over() {
            let place = self.next.fetch_add(1, Ordering::Relaxed);
            let Some(&face) = self.faces.get(place) else { break };
            out.push((place, self.one(face)));
        }
        out
    }

    fn all(&self, threads: usize) -> Vec<(usize, Done)> {
        let more = threads.min(self.faces.len()).saturating_sub(1);
        let mut out = std::thread::scope(|scope| {
            // A system without threads, or without any left, does the work in this one.
            let spawn = |_| std::thread::Builder::new().spawn_scoped(scope, || self.work()).ok();
            let others: Vec<_> = (0..more).map_while(spawn).collect();
            let mut out = self.work();
            for other in others {
                out.extend(other.join().unwrap_or_default());
            }
            out
        });
        out.sort_unstable_by_key(|(place, _)| *place);
        out
    }
}

/// A point of the body mesh: one of the shared samples, or one inside the face of a number (from 1).
type Point = (usize, u64);

/// Of each vertex of the face at `place` its point, if other vertices can have the same: on the boundary,
/// and on the two sides of a cut.
fn shared(mesh: &FaceMesh, place: usize) -> Vec<Option<Point>> {
    let of = |v: &VertexRef| match v {
        VertexRef::Boundary { index, .. } => Some((0, *index)),
        VertexRef::Interior { .. } => None,
    };
    let mut out: Vec<Option<Point>> = mesh.verts().iter().map(of).collect();
    for v in mesh.twins().iter().flatten().filter_map(|v| usize::try_from(*v).ok()) {
        if let (Some(slot), Some(same)) = (out.get_mut(v), mesh.same.get(v)) {
            *slot = Some((place + 1, *same));
        }
    }
    out
}

/// The place of a face, and an edge within it as places in the vertices of its mesh.
type Inner = (usize, [u64; 2]);

/// Of each face, the inner edges that have to be split so that every edge of the body mesh has two triangles:
/// as places in the vertices of the face mesh.
fn doubles(done: &[(usize, Done)]) -> Vec<Vec<[u64; 2]>> {
    // Of each pair of shared points: the triangles at it in all, and the edges within a face.
    let mut pairs: BTreeMap<[Point; 2], (usize, Vec<Inner>)> = BTreeMap::new();
    for (place, (_, d)) in done.iter().enumerate() {
        let Ok(mesh) = &d.mesh else { continue };
        let shared = shared(mesh, place);
        let at = |v: u64| usize::try_from(v).ok().and_then(|v| shared.get(v).copied().flatten());
        let mut own: Vec<[u64; 2]> = Vec::new();
        for t in mesh.tris() {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                own.push([a.min(b), a.max(b)]);
            }
        }
        own.sort_unstable();
        for same in own.chunk_by(|x, y| x == y) {
            let [a, b] = same[0];
            let (Some(i), Some(j)) = (at(a), at(b)) else { continue };
            let (count, inner) = pairs.entry([i.min(j), i.max(j)]).or_default();
            *count += same.len();
            if same.len() > 1 {
                inner.push((place, [a, b]));
            }
        }
    }
    let mut out = vec![Vec::new(); done.len()];
    for (count, inner) in pairs.into_values().filter(|(count, _)| *count > 2) {
        // One inner edge may stay if nothing else has these two points.
        let kept = usize::from(count == 2 * inner.len());
        for (place, edge) in inner.into_iter().skip(kept) {
            if let Some(split) = out.get_mut(place) {
                split.push(edge);
            }
        }
    }
    out
}

/// Meshes a body (module docs). `threads` is at least one; `cancel` is looked at as rule 6 says.
pub fn tessellate(
    body: &Body,
    frame: FrameRef,
    tolerance: TessTolerance,
    threads: usize,
    cancel: &AtomicBool,
) -> Result<Tessellation, TessError> {
    let within = |x: f64, [least, most]: [f64; 2]| x >= least && x <= most;
    if !(within(tolerance.chordal_m, CHORDAL_RANGE_M) && within(tolerance.angular_rad, ANGULAR_RANGE_RAD)) {
        return Err(TessError::BadTolerance);
    }
    let go_on = || if cancel.load(Ordering::Relaxed) { Err(TessError::Cancelled) } else { Ok(()) };
    go_on()?;
    let pcurves = derive_pcurves(body, DEFAULT_TOL_M).map_err(|_| TessError::Pcurves)?;
    go_on()?;
    let edge = EdgeTessParams::new(EDGE_SHARE * tolerance.chordal_m, tolerance.angular_rad);
    let edge = edge.map_err(|e| TessError::Edges(EdgeTessError::Sample(e)))?;
    let edges = tessellate_edges(body, &pcurves, &edge).map_err(TessError::Edges)?;
    let face = FaceMeshParams::new(tolerance.chordal_m).map_err(|_| TessError::BadTolerance)?;
    let face = face.refined_to(tolerance.angular_rad);
    let refine = RefineParams {
        max_tris_face: tolerance.max_tris_face,
        ..RefineParams::new(tolerance.chordal_m, tolerance.angular_rad)
    };
    let mut faces: Vec<FaceIx> = (0..body.faces().len()).map(FaceIx::at).collect();
    faces.sort_by(|a, b| body.face(*a).map(|f| f.id()).cmp(&body.face(*b).map(|f| f.id())));
    let max_tris_body = tolerance.max_tris_body;
    let start = |edges, faces| Job {
        body,
        pcurves: &pcurves,
        edges,
        faces,
        face,
        refine,
        next: AtomicUsize::new(0),
        triangles: AtomicUsize::new(0),
        max_tris_body,
        cancel,
    };
    let mut job = start(edges, faces);
    let mut done = job.all(threads);
    if let Some(finer) = finer_edges(&job, &done, &edge, &start)? {
        let edges = tessellate_edges_finer(body, &pcurves, &edge, &finer).map_err(TessError::Edges)?;
        job = start(edges, job.faces);
        done = job.all(threads);
    }
    job.part(&mut done);
    go_on()?;
    if job.triangles.load(Ordering::Relaxed) > tolerance.max_tris_body {
        return Err(TessError::TooManyTriangles { limit: tolerance.max_tris_body });
    }
    if done.len() != job.faces.len() {
        return Err(TessError::Incomplete);
    }
    join(&job, frame, done)
}

/// Rule 6: the chordal tolerance of each edge that has one of its own, if that gives any more face a mesh.
fn finer_edges<'a>(
    job: &Job<'a>,
    done: &[(usize, Done)],
    params: &EdgeTessParams,
    start: &dyn Fn(EdgeTess, Vec<FaceIx>) -> Job<'a>,
) -> Result<Option<Vec<Option<f64>>>, TessError> {
    let crossed = |r: &FaceFailReason| {
        matches!(
            r,
            FaceFailReason::SelfIntersectingBoundary
                | FaceFailReason::CentroidNotInside { .. }
                | FaceFailReason::BoundaryNotConforming
                | FaceFailReason::OrientationMismatch
                | FaceFailReason::Cut
        )
    };
    let mut left: Vec<FaceIx> = Vec::new();
    for (place, d) in done {
        if let (Some(&face), Err(reason)) = (job.faces.get(*place), &d.mesh) {
            if crossed(reason) {
                left.push(face);
            }
        }
    }
    let mut out = vec![None; job.body.edges().len()];
    let mut any = false;
    let mut chordal_m = params.chordal_m;
    for _ in 0..FINER {
        chordal_m *= 0.0625;
        if left.is_empty() || chordal_m < FINEST_M || job.is_over() {
            break;
        }
        let mut trial = out.clone();
        for &face in &left {
            finer(job.body, face, chordal_m, &mut trial);
        }
        // More samples than allowed: this face stays without a mesh.
        let Ok(edges) = tessellate_edges_finer(job.body, job.pcurves, params, &trial) else { break };
        let attempt = start(edges, left);
        let mut still = Vec::new();
        for &face in &attempt.faces {
            match mesh_face(job.body, job.pcurves, &attempt.edges, face, &job.face) {
                Ok(_) => {
                    any = true;
                    finer(job.body, face, chordal_m, &mut out);
                }
                Err(e) if crossed(&e.reason) => still.push(face),
                Err(_) => {}
            }
        }
        left = still;
    }
    Ok(any.then_some(out))
}

/// Gives the edges of a face a chordal tolerance of their own, unless they have a smaller one.
fn finer(body: &Body, face: FaceIx, chordal_m: f64, out: &mut [Option<f64>]) {
    let loops = body.face(face).map_or(&[][..], |f| f.loops());
    for &c in loops.iter().filter_map(|&l| body.r#loop(l)).flat_map(|l| l.coedges()) {
        let Some(slot) = body.coedge(c).and_then(|c| out.get_mut(c.edge().index())) else { continue };
        if slot.is_none_or(|t| chordal_m < t) {
            *slot = Some(chordal_m);
        }
    }
}

/// One mesh from the faces.
fn join(job: &Job<'_>, frame: FrameRef, done: Vec<(usize, Done)>) -> Result<Tessellation, TessError> {
    let samples = &job.edges.points;
    let index = |i: u64| usize::try_from(i).ok().filter(|i| *i < samples.len());
    // The samples that a triangle uses, in their order; the others belong to faces that are missing.
    let mut number = vec![None; samples.len()];
    for v in done.iter().filter_map(|(_, d)| d.mesh.as_ref().ok()).flat_map(FaceMesh::verts) {
        if let VertexRef::Boundary { index: i, .. } = v {
            if let Some(slot) = index(*i).and_then(|i| number.get_mut(i)) {
                *slot = Some(0_u64);
            }
        }
    }
    let mut points = Vec::new();
    for (slot, p) in number.iter_mut().zip(samples).filter(|(slot, _)| slot.is_some()) {
        *slot = Some(points.len() as u64);
        points.push(*p);
    }
    let mut out = Tessellation {
        mesh: Mesh::from_points(frame, &[], &[]).map_err(TessError::Mesh)?,
        face_of_triangle: Vec::new(),
        faces: Vec::with_capacity(done.len()),
        failed_faces: Vec::new(),
        coarse_faces: Vec::new(),
        edge_reports: job.edges.reports.clone(),
        achieved_chordal_m: 0.0,
        achieved_angular_rad: 0.0,
    };
    let mut triangles: Vec<[u64; 3]> = Vec::new();
    for ((_, done), &ix) in done.into_iter().zip(&job.faces) {
        let id = job.body.face(ix).map(|f| f.id().clone()).ok_or(TessError::Incomplete)?;
        let place = out.faces.len() as u32;
        out.faces.push(id.clone());
        let mesh = match done.mesh {
            Ok(mesh) => mesh,
            Err(reason) => {
                out.failed_faces.push(FaceIssue { face: id, ix, problem: FaceProblem::Failed(reason) });
                continue;
            }
        };
        let [achieved_chordal_m, achieved_angular_rad] = done.achieved;
        out.achieved_chordal_m = larger(out.achieved_chordal_m, achieved_chordal_m);
        out.achieved_angular_rad = larger(out.achieved_angular_rad, achieved_angular_rad);
        if let Some(cause) = done.coarse {
            let problem = FaceProblem::Coarse { cause, achieved_chordal_m, achieved_angular_rad };
            out.coarse_faces.push(FaceIssue { face: id, ix, problem });
        }
        let mut own = Vec::with_capacity(mesh.verts().len());
        // The sides of a cut are one line in the body.
        let mut inside: BTreeMap<u64, u64> = BTreeMap::new();
        for (v, same) in mesh.verts().iter().zip(&mesh.same) {
            own.push(match v {
                VertexRef::Boundary { index: i, .. } => index(*i).and_then(|i| number.get(i).copied().flatten()),
                VertexRef::Interior { xyz, .. } => Some(*inside.entry(*same).or_insert_with(|| {
                    points.push(*xyz);
                    points.len() as u64 - 1
                })),
            });
        }
        for t in mesh.tris() {
            let [a, b, c] = t.map(|v| usize::try_from(v).ok().and_then(|v| own.get(v).copied().flatten()));
            let (Some(a), Some(b), Some(c)) = (a, b, c) else { return Err(TessError::Incomplete) };
            triangles.push([a, b, c]);
            out.face_of_triangle.push(place);
        }
    }
    out.mesh = Mesh::from_points(frame, &points, &triangles).map_err(TessError::Mesh)?;
    Ok(out)
}
