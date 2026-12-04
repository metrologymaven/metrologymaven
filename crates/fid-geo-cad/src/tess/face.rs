//! Constrained parameter-space meshing of one trimmed face. Spec node `GEO.CAD.TESS.FACE`.
//!
//! [`mesh_face`] turns the loops of one face, already discretised by GEO.CAD.TESS.EDGE
//! ([`EdgeTess`]), into constrained boundaries in the face's parameter chart, fills the region
//! between them with a constrained Delaunay triangulation seeded with interior points spaced by
//! the surface's curvature, evaluates every interior vertex on the exact surface, and checks
//! the result before returning it. Any failure is a [`FaceFailed`] with a reason and no
//! triangles (REQ-005).
//!
//! # Pinned rules (order of checks first)
//!
//! 1. **Parameters** ([`FaceMeshParams::check`]), the face, and that the pcurves and the edge
//!    tessellation belong to the body ([`FaceFailReason::Mismatch`]); a face without loops is
//!    [`FaceFailReason::NoLoops`] (its whole surface would need a chart boundary this leaf
//!    does not invent).
//! 2. **Trimming.** [`TrimIndex::build`] of the face; an undecidable face (for example a torus
//!    whose seams make it doubly periodic, `Undecidable::DoublyPeriodicSeam`) fails with
//!    [`FaceFailReason::Trim`] before anything is meshed, because REQ-003 needs every centroid
//!    classified.
//! 3. **Boundary polygons.** Loops in face order, coedges in loop order, each coedge's samples
//!    in its own direction ([`CoedgeUv`](super::edge::CoedgeUv)): a mesh point is a shared
//!    vertex index plus its uv. A coedge without uv is [`FaceFailReason::Uv`]; a loop that winds a period
//!    (`FaceChart::loop_periods` not zero, a band without a seam edge) is
//!    [`FaceFailReason::WindingLoop`]. Chart copies follow GEO.CAD.TOPO.TRIM: in a periodic
//!    direction `P` each coedge after the first is shifted by `-round((s - e) / P) P` (`s` its
//!    first uv, `e` the previous coedge's last uv), and on a face with one periodic direction
//!    the second use of an edge whose two uses coincide on a period line (a sphere's meridian
//!    seam) is lifted one period to the material side, `+P` when the first use runs `-n`
//!    (`p = u`) or `+n` (`p = v`), mirrored on a reversed face. Consecutive points with the
//!    same vertex index whose uv agree within [`JOIN_REL`] relative per coordinate are one
//!    point, the first one's uv kept (coedge joints, loop closure: a closed edge's two ends
//!    differ by rounding); any other pair of points with the same uv is
//!    [`FaceFailReason::SelfIntersectingBoundary`] (a pinch or slit). Consecutive points with different uv are joined by a segment: a
//!    TESS.EDGE segment when they are consecutive samples of one coedge, else a connector
//!    (a pole of a sphere, a joint whose two pcurves disagree). A loop with fewer than three
//!    distinct points is [`FaceFailReason::DegenerateLoop`].
//! 4. **Metric chart.** `S_u` and `S_v` at the centre of the boundary's uv box give
//!    `su = 2^round(log2 |S_u|)` and `sv = 2^round(log2 |S_v|)` (mantissa compared with
//!    `sqrt 2`). Only these two lengths at that one point are used: the shear `S_u . S_v`
//!    and how the metric varies across the face are ignored; the predicate coordinates are `(u su, v sv)`, exact because the factors are
//!    powers of two, so every orientation decision is the uv chart's. A zero, non-finite or
//!    unrepresentable factor, or a coordinate that does not survive the scaling exactly, is
//!    [`FaceFailReason::MetricDegenerate`].
//! 5. **Seeds.** `kappa` is the largest `|k1|`, `|k2|` of GEO.NURBS curvature over a
//!    [`CURVATURE_GRID`]^2 grid of the uv box (degenerate points skipped and counted; that the
//!    grid maximum bounds the face is \[unverified\] for NURBS). The spacing is
//!    `h = sqrt(8 t / kappa)`, the chord of an arc of radius `1 / kappa` whose sagitta is `t`;
//!    `kappa = 0` (a plane) gives no seeds. `t` (`chordal_m`) only sets this seed spacing: the
//!    mesh is not claimed to meet a chordal bound, which GEO.CAD.TESS.REFINE owns. The metric box `W x H` gets `nx = ceil(W / h)`,
//!    `ny = ceil(H / h)` cells and the seeds `x0 + (W i) / nx`, `y0 + (H j) / ny` for
//!    `0 < i < nx`, `0 < j < ny`, row-major (`j` outer). More than `max_seeds` seeds widens
//!    `h` by 5/4 until they fit ([`FaceNote::SeedSpacingWidened`]). A seed closer than
//!    [`SEED_CLEARANCE`] `* min(W / nx, H / ny)` to a boundary segment is dropped, so no
//!    vertex is ever inserted on a boundary segment (REQ-002). The test uses buckets of the
//!    seed cells: every segment is registered in each cell its box (grown by the clearance)
//!    overlaps, at most [`REG_PER_CELL`] `* nx * ny` registrations in all
//!    ([`FaceFailReason::Budget`] `{ what: "buckets" }` before the next one is stored). Since
//!    `(nx - 1)(ny - 1) <= max_seeds` with `nx, ny >= 2`, `nx * ny <= 4 max_seeds`, so the
//!    bucket list holds at most `4 REG_PER_CELL max_seeds` entries of 16 bytes (32 MiB at the
//!    default 2^16 seeds).
//! 6. **Triangulation.** Four box corners (outside every loop), then the boundary points in
//!    list order, then the seeds in row-major order are inserted one at a time (walk from the
//!    last triangle, split, Lawson flips while the opposite vertex is strictly inside the
//!    circumcircle by the exact [`incircle`](super::predicates::incircle)). Then every boundary
//!    segment, loop by loop, is recovered by flipping the edges that cross it (Sloan 1993 \[unverified reference
//!    details\]); a crossed edge that is already a boundary segment, or a vertex exactly on the
//!    open segment, is [`FaceFailReason::SelfIntersectingBoundary`] (AC-4). The new edges are
//!    flipped back to constrained Delaunay.
//! 7. **Region.** Triangles are coloured by parity of boundary segments crossed from the box
//!    corner; odd parity is the face (outer loop minus holes, AC-2). On a periodic chart
//!    GEO.CAD.TOPO.TRIM puts the material on the left of each loop, which for a clockwise
//!    non-winding loop is the rest of the period band, not the polygon; such a face (the
//!    meridian hemisphere and the cone sector of `fixtures/geo/cad/topo`) fails the centroid
//!    check below rather than being meshed on the wrong side.
//! 8. **Output and checks.** A triangle with two corners on the same shared vertex index (a
//!    sphere pole: two chart points of one surface point) has zero area in 3-D and is dropped
//!    ([`FaceNote::PoleTrianglesDropped`]). Triangles are counterclockwise in uv for a `Same`
//!    face and reversed for a `Reversed` one. Then, for every triangle: its centroid
//!    `((a + b) + c) / 3` in uv must be [`TrimClass::Inside`] at `trim_tol_m`
//!    ([`FaceFailReason::CentroidNotInside`], REQ-003), and its 3-D normal
//!    `(B - A) x (C - A)` must agree with the face's outward normal `+-(S_u x S_v)` at the
//!    centroid by more than [`ORIENT_MARGIN`] times the product of their lengths
//!    ([`FaceFailReason::OrientationMismatch`]); every TESS.EDGE segment must be an edge of
//!    exactly one triangle ([`FaceFailReason::BoundaryNotConforming`], REQ-002). Near a
//!    singular chart point (a cone apex, where every `u` maps to one point) a triangle that
//!    fans from the point to two vertices of one parameter line is collinear in 3-D; the
//!    orientation check refuses it, so such faces fail rather than return a degenerate
//!    triangle.
//!    [`FaceChecks`] counts every check made. Vertices are listed boundary points first (list
//!    order), then seeds (row-major), only those a triangle uses; each triangle starts at its
//!    smallest vertex number (orientation kept) and the list is sorted, so the output does not
//!    depend on memory layout (REQ-006).
//!
//! # Bounds
//!
//! Every walk step, flip, predicate group, bucket registration and classification counts
//! against `max_work` ([`FaceFailReason::Budget`] beyond it), so the work is bounded however
//! the caller's input is shaped; the seeds are bounded by `max_seeds`.
//!
//! # Determinism (D0, KNP-1)
//!
//! Binary64 `+ - * /` one operation at a time (no fused multiply-add, comparisons instead of
//! the float minimum and maximum), `sqrt` and `hypot` from `fid_num`, surface evaluation only
//! inside GEO.NURBS, exact predicates, vectors only, fixed insertion and recovery order.
//! Nothing panics.

use core::cmp::Ordering;
use core::fmt;
use std::collections::{BTreeMap, VecDeque};

use super::edge::{EdgeTess, UvError};
use super::predicates::{incircle, orient};
use crate::topo::model::{Body, CoedgeIx, FaceIx, LoopIx, Sense, TopologyId};
use crate::topo::pcurve::{hypot, larger, Pcurves, Surf, DEFAULT_TOL_M};
use crate::topo::trim::{classify_uv, TrimClass, TrimError, TrimIndex, Undecidable};
use fid_geo_nurbs::Surface;

/// Default bound on the interior seeds of one face: 2^16.
pub const DEFAULT_MAX_SEEDS: usize = 65_536;
/// Largest accepted `max_seeds`: 2^22.
pub const MAX_SEEDS_LIMIT: usize = 4_194_304;
/// Default work bound (walk steps, flips, predicate groups, classifications): 2^27.
pub const DEFAULT_MAX_WORK: u64 = 134_217_728;
/// Largest accepted `max_work`: 2^40.
pub const MAX_WORK_LIMIT: u64 = 1_099_511_627_776;
/// A seed closer than this fraction of the seed spacing to a boundary segment is dropped.
pub const SEED_CLEARANCE: f64 = 0.5;
/// Curvature samples per direction over the face's uv box.
pub const CURVATURE_GRID: usize = 9;
/// Relative margin of the orientation check: `2^-40`.
pub const ORIENT_MARGIN: f64 = 1.0 / 1_099_511_627_776.0;
/// A seam vertex lies on a period line when within this fraction of the period: `2^-40`.
const PERIOD_LINE_REL: f64 = 1.0 / 1_099_511_627_776.0;
/// Consecutive points of one vertex index closer than this (relative, per uv coordinate) are
/// one point: `2^-32`.
pub const JOIN_REL: f64 = 1.0 / 4_294_967_296.0;
/// Bucket registrations allowed per seed cell (the memory bound of the seed clearance test).
pub const REG_PER_CELL: usize = 8;
/// Seed spacing growth when the seeds exceed `max_seeds`.
const WIDEN: f64 = 1.25;
/// Cells of the seed grid per direction above which the grid is refused (2^24).
const MAX_CELLS_PER_DIM: f64 = 16_777_216.0;
/// No triangle slot or vertex number reaches this.
const NONE: u32 = u32::MAX;

// ---------------------------------------------------------------- public types

/// Tolerances and limits of [`mesh_face`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceMeshParams {
    /// Chordal tolerance `t`, metres; finite and positive. It only sets the seed spacing
    /// `sqrt(8 t / kappa)`; the mesh is not claimed to be within `t` of the surface
    /// (GEO.CAD.TESS.REFINE owns that).
    pub chordal_m: f64,
    /// Boundary band of the REQ-003 centroid classification, metres; finite and positive.
    pub trim_tol_m: f64,
    /// Most interior seeds, at most [`MAX_SEEDS_LIMIT`].
    pub max_seeds: usize,
    /// Work bound, 1 to [`MAX_WORK_LIMIT`].
    pub max_work: u64,
}

impl FaceMeshParams {
    /// Checked parameters with `trim_tol_m` = [`DEFAULT_TOL_M`], [`DEFAULT_MAX_SEEDS`] and
    /// [`DEFAULT_MAX_WORK`].
    pub fn new(chordal_m: f64) -> Result<FaceMeshParams, FaceFailReason> {
        let p = FaceMeshParams {
            chordal_m,
            trim_tol_m: DEFAULT_TOL_M,
            max_seeds: DEFAULT_MAX_SEEDS,
            max_work: DEFAULT_MAX_WORK,
        };
        p.check()?;
        Ok(p)
    }

    /// Every field in range (the fields are public, so [`mesh_face`] calls this first).
    pub fn check(&self) -> Result<(), FaceFailReason> {
        if !(self.chordal_m.is_finite() && self.chordal_m > 0.0) {
            return Err(FaceFailReason::BadParams { what: "chordal_m" });
        }
        if !(self.trim_tol_m.is_finite() && self.trim_tol_m > 0.0) {
            return Err(FaceFailReason::BadParams { what: "trim_tol_m" });
        }
        if self.max_seeds > MAX_SEEDS_LIMIT {
            return Err(FaceFailReason::BadParams { what: "max_seeds" });
        }
        if !(1..=MAX_WORK_LIMIT).contains(&self.max_work) {
            return Err(FaceFailReason::BadParams { what: "max_work" });
        }
        Ok(())
    }
}

/// Why a face has no mesh (REQ-005). Every variant comes with no triangles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FaceFailReason {
    /// A parameter is out of range (the field name).
    BadParams { what: &'static str },
    /// The face index is not in the body.
    UnknownFace,
    /// The pcurves or the edge tessellation do not belong to this body.
    Mismatch,
    /// The face has no loops.
    NoLoops,
    /// GEO.CAD.TOPO.TRIM could not index or decide the face.
    Trim(TrimError),
    /// The coedge has no uv samples.
    Uv { coedge: CoedgeIx, error: UvError },
    /// The loop winds a period in the chart (no seam edge closes it).
    WindingLoop { r#loop: LoopIx },
    /// The loop has fewer than three distinct points.
    DegenerateLoop { r#loop: LoopIx },
    /// The boundary polygons cross, touch or repeat a point (AC-4).
    SelfIntersectingBoundary,
    /// The surface could not be evaluated at a needed parameter.
    SurfaceEval,
    /// The metric scale of the chart is zero, not finite or not representable.
    MetricDegenerate,
    /// `max_work` was exceeded (or the seed grid is too large to index).
    Budget { what: &'static str },
    /// A TESS.EDGE segment is not an edge of exactly one triangle (REQ-002).
    BoundaryNotConforming,
    /// A triangle's centroid is not classified Inside (REQ-003).
    CentroidNotInside { class: TrimClass },
    /// A triangle's normal does not agree with the face's outward normal (REQ-003).
    OrientationMismatch,
    /// The triangulation lost an invariant (never expected; fails closed).
    Triangulation,
}

impl FaceFailReason {
    /// Stable variant name.
    pub fn code(&self) -> &'static str {
        match self {
            FaceFailReason::BadParams { .. } => "BadParams",
            FaceFailReason::UnknownFace => "UnknownFace",
            FaceFailReason::Mismatch => "Mismatch",
            FaceFailReason::NoLoops => "NoLoops",
            FaceFailReason::Trim(_) => "Trim",
            FaceFailReason::Uv { .. } => "Uv",
            FaceFailReason::WindingLoop { .. } => "WindingLoop",
            FaceFailReason::DegenerateLoop { .. } => "DegenerateLoop",
            FaceFailReason::SelfIntersectingBoundary => "SelfIntersectingBoundary",
            FaceFailReason::SurfaceEval => "SurfaceEval",
            FaceFailReason::MetricDegenerate => "MetricDegenerate",
            FaceFailReason::Budget { .. } => "Budget",
            FaceFailReason::BoundaryNotConforming => "BoundaryNotConforming",
            FaceFailReason::CentroidNotInside { .. } => "CentroidNotInside",
            FaceFailReason::OrientationMismatch => "OrientationMismatch",
            FaceFailReason::Triangulation => "Triangulation",
        }
    }
}

impl fmt::Display for FaceFailReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FaceFailReason::BadParams { what } => write!(f, "face mesh parameter {what} is out of range"),
            FaceFailReason::Trim(e) => write!(f, "trimming: {e}"),
            FaceFailReason::Uv { coedge, error } => write!(f, "coedge {} has no uv: {}", coedge.index(), error.code()),
            FaceFailReason::WindingLoop { r#loop } => write!(f, "loop {} winds a period", r#loop.index()),
            FaceFailReason::DegenerateLoop { r#loop } => {
                write!(f, "loop {} has fewer than three distinct points", r#loop.index())
            }
            FaceFailReason::Budget { what } => write!(f, "face meshing exceeded its {what} bound"),
            FaceFailReason::CentroidNotInside { class } => {
                write!(f, "a triangle centroid is classified {} by the trimming", class.letter())
            }
            other => f.write_str(other.code()),
        }
    }
}

/// REQ-005: the face that has no mesh, its ID when it exists, and why.
#[derive(Debug, Clone, PartialEq)]
pub struct FaceFailed {
    pub face: FaceIx,
    pub id: Option<TopologyId>,
    pub reason: FaceFailReason,
}

impl fmt::Display for FaceFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.id {
            Some(id) => write!(f, "face {id} failed: {}", self.reason),
            None => write!(f, "face {} failed: {}", self.face.index(), self.reason),
        }
    }
}

impl core::error::Error for FaceFailed {}

/// One mesh vertex of a face mesh.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VertexRef {
    /// A boundary point: the shared vertex index of [`EdgeTess::points`] and its uv in this
    /// face's chart (a seam sample appears once per chart side, with the same index).
    Boundary { index: u64, uv: [f64; 2] },
    /// An interior seed: its uv and `S(u, v)` (REQ-001).
    Interior { uv: [f64; 2], xyz: [f64; 3] },
}

impl VertexRef {
    /// The vertex's uv in the face chart.
    pub fn uv(&self) -> [f64; 2] {
        match *self {
            VertexRef::Boundary { uv, .. } | VertexRef::Interior { uv, .. } => uv,
        }
    }
}

/// Non-fatal findings of [`mesh_face`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FaceNote {
    /// More seeds than `max_seeds` at the curvature spacing: the spacing was widened.
    SeedSpacingWidened { wanted_m: f64, used_m: f64 },
    /// Curvature samples skipped because the surface is degenerate there (or failed).
    CurvatureSamplesSkipped { count: usize },
    /// Zero-area triangles dropped: two corners are chart copies of one shared vertex (a
    /// sphere pole). A dropped triangle that held a TESS.EDGE segment makes the REQ-002 check
    /// fail, so nothing is lost silently.
    PoleTrianglesDropped { count: usize },
    /// Consecutive samples of one coedge with bit-identical uv, merged (zero-length segments
    /// that cannot be triangle edges; excluded from the REQ-002 count).
    ZeroLengthSegments { count: usize },
}

/// How many checks [`mesh_face`] made on its result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FaceChecks {
    /// TESS.EDGE segments found as an edge of exactly one triangle (REQ-002).
    pub boundary_segments: usize,
    /// Triangle centroids classified Inside (REQ-003).
    pub centroids_inside: usize,
    /// Triangle normals checked against the face normal (REQ-003).
    pub orientations: usize,
    /// Interior vertices evaluated on the surface (REQ-001).
    pub interior_vertices: usize,
}

/// What happened to the seeds.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SeedReport {
    /// Curvature bound used, 1/m (0 for a plane).
    pub kappa: f64,
    /// Seed spacing in metric chart units (metres only as far as the power-of-two metric at
    /// the chart centre is the surface's, shear ignored); `None` when there are no seeds. Set
    /// from `chordal_m`, not a chordal bound.
    pub spacing_m: Option<f64>,
    /// Grid seeds planned.
    pub planned: usize,
    /// Dropped for being closer than the clearance to a boundary segment.
    pub dropped_near_boundary: usize,
    /// Inserted seeds that ended up in a triangle of the face.
    pub used: usize,
}

/// The mesh of one face (REQ-004: every triangle belongs to [`FaceMesh::face`]).
#[derive(Debug, Clone, PartialEq)]
pub struct FaceMesh {
    face: TopologyId,
    face_ix: FaceIx,
    verts: Vec<VertexRef>,
    tris: Vec<[u64; 3]>,
    notes: Vec<FaceNote>,
    checks: FaceChecks,
    seeds: SeedReport,
    metric: [f64; 2],
}

impl FaceMesh {
    /// The source face's ID, carried by every triangle (REQ-004).
    pub fn face(&self) -> &TopologyId {
        &self.face
    }

    /// The source face's index.
    pub fn face_ix(&self) -> FaceIx {
        self.face_ix
    }

    /// The vertices the triangles use.
    pub fn verts(&self) -> &[VertexRef] {
        &self.verts
    }

    /// Triangles as positions in [`FaceMesh::verts`], oriented by the face sense.
    pub fn tris(&self) -> &[[u64; 3]] {
        &self.tris
    }

    /// Non-fatal findings.
    pub fn notes(&self) -> &[FaceNote] {
        &self.notes
    }

    /// The checks made.
    pub fn checks(&self) -> FaceChecks {
        self.checks
    }

    /// The seeds.
    pub fn seeds(&self) -> SeedReport {
        self.seeds
    }

    /// The power-of-two metric factors `[su, sv]` of the chart.
    pub fn metric(&self) -> [f64; 2] {
        self.metric
    }
}

// ---------------------------------------------------------------- small helpers

type Fail = FaceFailReason;

fn abs(x: f64) -> f64 {
    if x < 0.0 {
        -x
    } else {
        x
    }
}

fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

fn norm3(a: [f64; 3]) -> Option<f64> {
    let n = hypot(hypot(a[0], a[1])?, a[2])?;
    n.is_finite().then_some(n)
}

/// `floor(x + 0.5)` as an integer; `None` when not finite or beyond `2^40`.
fn round_k(x: f64) -> Option<i64> {
    let k = (x + 0.5).floor();
    (k.is_finite() && abs(k) <= 1_099_511_627_776.0).then_some(k as i64)
}

/// The power of two nearest `x` (mantissa against `sqrt 2`); `None` unless `x` is a positive
/// normal binary64 whose rounded power is normal.
fn pow2_near(x: f64) -> Option<f64> {
    if !(x.is_finite() && x >= f64::MIN_POSITIVE) {
        return None;
    }
    let bits = x.to_bits();
    let mut e = ((bits >> 52) & 0x7ff) as i64 - 1023;
    let mant = f64::from_bits((bits & ((1u64 << 52) - 1)) | (1023u64 << 52));
    if mant >= core::f64::consts::SQRT_2 {
        e += 1;
    }
    if !(-1022..=1023).contains(&e) {
        return None;
    }
    Some(f64::from_bits(((e + 1023) as u64) << 52))
}

/// `S`, `S_u`, `S_v` at one parameter.
type Derivs1 = ([f64; 3], [f64; 3], [f64; 3]);

/// `S`, `S_u`, `S_v` at `uv` (periodic NURBS coordinates reduced like GEO.CAD.TOPO.PCURVE).
fn eval1(s: Surf<'_>, uv: [f64; 2]) -> Result<Derivs1, Fail> {
    let [u, v] = s.param(uv);
    let d = match s {
        Surf::A(a) => a.eval(u, v, 1),
        Surf::N(n) => n.eval(u, v, 1),
    }
    .map_err(|_| Fail::SurfaceEval)?;
    match (d.su, d.sv) {
        (Some(su), Some(sv)) => {
            let all = [d.p, su, sv];
            if all.iter().all(|w| w.iter().all(|x| x.is_finite())) {
                Ok((d.p, su, sv))
            } else {
                Err(Fail::SurfaceEval)
            }
        }
        _ => Err(Fail::SurfaceEval),
    }
}

/// Largest `|k1|`, `|k2|` at `uv`; `None` at a degenerate point or on failure.
fn kappa_at(s: Surf<'_>, uv: [f64; 2]) -> Option<f64> {
    let [u, v] = s.param(uv);
    let c = match s {
        Surf::A(a) => a.curvature(u, v),
        Surf::N(n) => n.curvature(u, v),
    };
    match c {
        Ok(Some(c)) if c.k1.is_finite() && c.k2.is_finite() => Some(larger(abs(c.k1), abs(c.k2))),
        _ => None,
    }
}

/// Distance from `p` to the segment `[a, b]` in the metric chart (quality only, rounded).
fn seg_dist2(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let e = [b[0] - a[0], b[1] - a[1]];
    let ee = e[0] * e[0] + e[1] * e[1];
    let w = [p[0] - a[0], p[1] - a[1]];
    let s = if ee > 0.0 { (w[0] * e[0] + w[1] * e[1]) / ee } else { 0.0 };
    // The nearest point: an end when the foot parameter leaves (0, 1) (or is NaN).
    let foot = if s > 0.0 && s < 1.0 {
        [a[0] + s * e[0], a[1] + s * e[1]]
    } else if s >= 1.0 {
        b
    } else {
        a
    };
    let f = [foot[0] - p[0], foot[1] - p[1]];
    match hypot(f[0], f[1]) {
        Some(d) if d.is_finite() => d,
        _ => 0.0,
    }
}

/// Adds `n` to the work counter; [`FaceFailReason::Budget`] beyond `max`.
fn spend(work: &mut u64, n: u64, max: u64) -> Result<(), Fail> {
    *work = work.saturating_add(n);
    if *work > max {
        return Err(Fail::Budget { what: "max_work" });
    }
    Ok(())
}

// ---------------------------------------------------------------- the triangulation

/// Index of `v` in a triangle, if any.
fn pos(t: [u32; 3], v: u32) -> Option<usize> {
    t.iter().position(|&x| x == v)
}

struct Cdt {
    pts: Vec<[f64; 2]>,
    tri: Vec<[u32; 3]>,
    /// Neighbour across the edge opposite corner `i`.
    nbr: Vec<[u32; 3]>,
    /// The edge opposite corner `i` is a boundary segment.
    con: Vec<[bool; 3]>,
    /// A triangle incident to every vertex.
    vt: Vec<u32>,
    last: u32,
    work: u64,
    max_work: u64,
}

impl Cdt {
    fn tick(&mut self, n: u64) -> Result<(), Fail> {
        self.work = self.work.saturating_add(n);
        if self.work > self.max_work {
            return Err(Fail::Budget { what: "max_work" });
        }
        Ok(())
    }

    fn p(&self, v: u32) -> Result<[f64; 2], Fail> {
        self.pts.get(v as usize).copied().ok_or(Fail::Triangulation)
    }

    fn t(&self, t: u32) -> Result<[u32; 3], Fail> {
        self.tri.get(t as usize).copied().ok_or(Fail::Triangulation)
    }

    fn nb(&self, t: u32) -> Result<[u32; 3], Fail> {
        self.nbr.get(t as usize).copied().ok_or(Fail::Triangulation)
    }

    fn cn(&self, t: u32) -> Result<[bool; 3], Fail> {
        self.con.get(t as usize).copied().ok_or(Fail::Triangulation)
    }

    fn orient(&self, a: u32, b: u32, c: u32) -> Result<Ordering, Fail> {
        orient(self.p(a)?, self.p(b)?, self.p(c)?).ok_or(Fail::Triangulation)
    }

    fn incircle(&self, a: u32, b: u32, c: u32, d: u32) -> Result<Ordering, Fail> {
        incircle(self.p(a)?, self.p(b)?, self.p(c)?, self.p(d)?).ok_or(Fail::Triangulation)
    }

    /// Corner `i` opposite the edge `{u, w}` of triangle `t`.
    fn edge_ix(&self, t: u32, u: u32, w: u32) -> Result<usize, Fail> {
        let x = self.t(t)?;
        for i in 0..3 {
            let (a, b) = (x[(i + 1) % 3], x[(i + 2) % 3]);
            if (a == u && b == w) || (a == w && b == u) {
                return Ok(i);
            }
        }
        Err(Fail::Triangulation)
    }

    fn set_vt(&mut self, t: u32) -> Result<(), Fail> {
        let x = self.t(t)?;
        for v in x {
            let slot = self.vt.get_mut(v as usize).ok_or(Fail::Triangulation)?;
            *slot = t;
        }
        Ok(())
    }

    /// Makes `t` and `n` neighbours across their common edge `{u, w}` (`n` may be `NONE`),
    /// keeping the boundary flag `n` holds.
    fn glue(&mut self, t: u32, u: u32, w: u32, n: u32) -> Result<(), Fail> {
        let i = self.edge_ix(t, u, w)?;
        let mut flag = false;
        if n != NONE {
            let j = self.edge_ix(n, u, w)?;
            flag = self.cn(n)?[j];
            let nn = self.nbr.get_mut(n as usize).ok_or(Fail::Triangulation)?;
            nn[j] = t;
        }
        let tn = self.nbr.get_mut(t as usize).ok_or(Fail::Triangulation)?;
        tn[i] = n;
        let tc = self.con.get_mut(t as usize).ok_or(Fail::Triangulation)?;
        tc[i] = flag;
        Ok(())
    }

    fn put(&mut self, t: u32, x: [u32; 3]) -> Result<(), Fail> {
        let slot = self.tri.get_mut(t as usize).ok_or(Fail::Triangulation)?;
        *slot = x;
        let c = self.con.get_mut(t as usize).ok_or(Fail::Triangulation)?;
        *c = [false; 3];
        Ok(())
    }

    fn push(&mut self, x: [u32; 3]) -> Result<u32, Fail> {
        let t = u32::try_from(self.tri.len()).map_err(|_| Fail::Budget { what: "triangles" })?;
        if t == NONE {
            return Err(Fail::Budget { what: "triangles" });
        }
        self.tri.push(x);
        self.nbr.push([NONE; 3]);
        self.con.push([false; 3]);
        Ok(t)
    }

    /// The neighbour of `t` across `{u, w}`.
    fn across(&self, t: u32, u: u32, w: u32) -> Result<u32, Fail> {
        let i = self.edge_ix(t, u, w)?;
        Ok(self.nb(t)?[i])
    }

    fn new(box_pts: [[f64; 2]; 4], n_pts: usize, max_work: u64) -> Result<Cdt, Fail> {
        let mut pts = Vec::with_capacity(n_pts + 4);
        pts.extend_from_slice(&box_pts);
        let mut c = Cdt {
            pts,
            tri: Vec::with_capacity(2 * n_pts + 8),
            nbr: Vec::with_capacity(2 * n_pts + 8),
            con: Vec::with_capacity(2 * n_pts + 8),
            vt: vec![0, 0, 0, 0],
            last: 0,
            work: 0,
            max_work,
        };
        let t0 = c.push([0, 1, 2])?;
        let t1 = c.push([0, 2, 3])?;
        c.glue(t0, 0, 2, t1)?;
        c.set_vt(t0)?;
        c.set_vt(t1)?;
        Ok(c)
    }

    /// The triangle containing `p` (closed), by a visibility walk from the last triangle.
    fn locate(&mut self, p: u32) -> Result<u32, Fail> {
        let mut t = self.last;
        let mut step = 0usize;
        loop {
            self.tick(1)?;
            let x = self.t(t)?;
            let nb = self.nb(t)?;
            let mut moved = false;
            for k in 0..3 {
                let i = (k + step) % 3;
                let (a, b) = (x[(i + 1) % 3], x[(i + 2) % 3]);
                if self.orient(a, b, p)? == Ordering::Less {
                    let n = nb[i];
                    if n == NONE {
                        return Err(Fail::Triangulation);
                    }
                    t = n;
                    moved = true;
                    break;
                }
            }
            if !moved {
                return Ok(t);
            }
            step += 1;
        }
    }

    /// Inserts vertex `p` (already in `pts`).
    fn insert(&mut self, p: u32) -> Result<(), Fail> {
        let t = self.locate(p)?;
        let x = self.t(t)?;
        let mut zeros = Vec::with_capacity(3);
        for i in 0..3 {
            if self.orient(x[(i + 1) % 3], x[(i + 2) % 3], p)? == Ordering::Equal {
                zeros.push(i);
            }
        }
        let mut stack: Vec<u32> = Vec::new();
        match zeros.as_slice() {
            [] => {
                let [a, b, c] = x;
                let (n_ab, n_bc, n_ca) = (self.across(t, a, b)?, self.across(t, b, c)?, self.across(t, c, a)?);
                self.put(t, [a, b, p])?;
                let t1 = self.push([b, c, p])?;
                let t2 = self.push([c, a, p])?;
                self.glue(t, a, b, n_ab)?;
                self.glue(t1, b, c, n_bc)?;
                self.glue(t2, c, a, n_ca)?;
                self.glue(t, b, p, t1)?;
                self.glue(t1, c, p, t2)?;
                self.glue(t2, a, p, t)?;
                for s in [t, t1, t2] {
                    self.set_vt(s)?;
                    stack.push(s);
                }
            }
            [i] => {
                // p on the edge opposite corner i: split both triangles.
                let i = *i;
                let (a, b, c) = (x[i], x[(i + 1) % 3], x[(i + 2) % 3]);
                let n = self.nb(t)?[i];
                if n == NONE {
                    return Err(Fail::Triangulation);
                }
                let y = self.t(n)?;
                let j = self.edge_ix(n, b, c)?;
                let d = y[j];
                let (n_ab, n_ca) = (self.across(t, a, b)?, self.across(t, c, a)?);
                let (n_bd, n_dc) = (self.across(n, b, d)?, self.across(n, d, c)?);
                self.put(t, [a, b, p])?;
                let t2 = self.push([a, p, c])?;
                self.put(n, [d, c, p])?;
                let n2 = self.push([d, p, b])?;
                self.glue(t, a, b, n_ab)?;
                self.glue(t2, c, a, n_ca)?;
                self.glue(n, d, c, n_dc)?;
                self.glue(n2, b, d, n_bd)?;
                self.glue(t, a, p, t2)?;
                self.glue(t, b, p, n2)?;
                self.glue(t2, c, p, n)?;
                self.glue(n, d, p, n2)?;
                for s in [t, t2, n, n2] {
                    self.set_vt(s)?;
                    stack.push(s);
                }
            }
            _ => return Err(Fail::SelfIntersectingBoundary),
        }
        self.last = t;
        // Lawson flips of the edges opposite p.
        while let Some(s) = stack.pop() {
            self.tick(1)?;
            let x = self.t(s)?;
            let Some(i) = pos(x, p) else { continue };
            let n = self.nb(s)?[i];
            if n == NONE || self.cn(s)?[i] {
                continue;
            }
            let (b, c) = (x[(i + 1) % 3], x[(i + 2) % 3]);
            let y = self.t(n)?;
            let d = y[self.edge_ix(n, b, c)?];
            if self.incircle(p, b, c, d)? == Ordering::Greater {
                self.flip(s, n, p, b, c, d)?;
                stack.push(s);
                stack.push(n);
            }
        }
        Ok(())
    }

    /// Flips the edge `{b, c}` of `t = (a, b, c)` (counterclockwise) and its neighbour `n`
    /// (opposite vertex `d`) into `t = (a, b, d)`, `n = (a, d, c)`.
    fn flip(&mut self, t: u32, n: u32, a: u32, b: u32, c: u32, d: u32) -> Result<(), Fail> {
        let (n_ab, n_ca) = (self.across(t, a, b)?, self.across(t, c, a)?);
        let (n_bd, n_dc) = (self.across(n, b, d)?, self.across(n, d, c)?);
        self.put(t, [a, b, d])?;
        self.put(n, [a, d, c])?;
        self.glue(t, a, b, n_ab)?;
        self.glue(t, b, d, n_bd)?;
        self.glue(n, d, c, n_dc)?;
        self.glue(n, c, a, n_ca)?;
        self.glue(t, a, d, n)?;
        self.set_vt(t)?;
        self.set_vt(n)?;
        Ok(())
    }

    /// A triangle holding the edge `{u, w}`, by rotating around `u`.
    fn find_edge(&mut self, u: u32, w: u32) -> Result<Option<u32>, Fail> {
        let start = *self.vt.get(u as usize).ok_or(Fail::Triangulation)?;
        // Counterclockwise around u, then clockwise from the start if a hull edge stops it.
        for dir in [1usize, 2usize] {
            let mut t = start;
            loop {
                self.tick(1)?;
                let x = self.t(t)?;
                let i = pos(x, u).ok_or(Fail::Triangulation)?;
                if x[(i + 1) % 3] == w || x[(i + 2) % 3] == w {
                    return Ok(Some(t));
                }
                let n = self.nb(t)?[(i + dir) % 3];
                if n == NONE {
                    break;
                }
                t = n;
                if t == start {
                    return Ok(None);
                }
            }
        }
        Ok(None)
    }

    /// `t = (a, b, c)` counterclockwise with `{b, c} = {u, w}`, its neighbour `n` and `d`.
    fn quad(&mut self, u: u32, w: u32) -> Result<Option<(u32, u32, [u32; 4])>, Fail> {
        let Some(t) = self.find_edge(u, w)? else { return Ok(None) };
        let i = self.edge_ix(t, u, w)?;
        let x = self.t(t)?;
        let (a, b, c) = (x[i], x[(i + 1) % 3], x[(i + 2) % 3]);
        let n = self.nb(t)?[i];
        if n == NONE {
            return Ok(None);
        }
        let d = self.t(n)?[self.edge_ix(n, b, c)?];
        Ok(Some((t, n, [a, b, c, d])))
    }

    /// Whether the edge `{p, q}` crosses the open segment `(va, vb)` in its interior.
    fn crosses(&self, p: u32, q: u32, va: u32, vb: u32) -> Result<bool, Fail> {
        let s1 = self.orient(va, vb, p)?;
        let s2 = self.orient(va, vb, q)?;
        if s1 == Ordering::Equal || s2 == Ordering::Equal || s1 == s2 {
            return Ok(false);
        }
        let s3 = self.orient(p, q, va)?;
        let s4 = self.orient(p, q, vb)?;
        Ok(s3 != Ordering::Equal && s4 != Ordering::Equal && s3 != s4)
    }

    fn mark(&mut self, u: u32, w: u32) -> Result<bool, Fail> {
        let Some(t) = self.find_edge(u, w)? else { return Ok(false) };
        let i = self.edge_ix(t, u, w)?;
        let n = self.nb(t)?[i];
        if let Some(c) = self.con.get_mut(t as usize) {
            c[i] = true;
        }
        if n != NONE {
            let j = self.edge_ix(n, u, w)?;
            if let Some(c) = self.con.get_mut(n as usize) {
                c[j] = true;
            }
        }
        Ok(true)
    }

    fn is_marked(&mut self, u: u32, w: u32) -> Result<bool, Fail> {
        let Some(t) = self.find_edge(u, w)? else { return Ok(false) };
        let i = self.edge_ix(t, u, w)?;
        Ok(self.cn(t)?[i])
    }

    /// The edges crossing the segment `va -> vb`, in walk order; `Ok(None)` when the edge
    /// already exists.
    fn crossing(&mut self, va: u32, vb: u32) -> Result<Option<Vec<(u32, u32)>>, Fail> {
        if self.find_edge(va, vb)?.is_some() {
            return Ok(None);
        }
        let pa = self.p(va)?;
        let pb = self.p(vb)?;
        let same_dir = |q: [f64; 2]| -> bool {
            let sx = |a: f64, b: f64| a.partial_cmp(&b);
            sx(q[0], pa[0]) == sx(pb[0], pa[0]) && sx(q[1], pa[1]) == sx(pb[1], pa[1])
        };
        // The triangle around va whose wedge holds the direction to vb.
        let start = *self.vt.get(va as usize).ok_or(Fail::Triangulation)?;
        let mut t = start;
        let mut first: Option<(u32, u32, u32)> = None;
        let mut guard = 0usize;
        loop {
            self.tick(1)?;
            guard += 1;
            let x = self.t(t)?;
            let i = pos(x, va).ok_or(Fail::Triangulation)?;
            let (b, c) = (x[(i + 1) % 3], x[(i + 2) % 3]);
            let ob = self.orient(va, b, vb)?;
            let oc = self.orient(va, c, vb)?;
            for (q, o) in [(b, ob), (c, oc)] {
                if o == Ordering::Equal && same_dir(self.p(q)?) {
                    // A vertex on the ray towards vb (vb itself was ruled out above).
                    return Err(Fail::SelfIntersectingBoundary);
                }
            }
            if ob == Ordering::Greater && oc == Ordering::Less {
                first = Some((t, b, c));
                break;
            }
            let n = self.nb(t)?[(i + 1) % 3];
            if n == NONE || n == start || guard > self.pts.len() + 8 {
                break;
            }
            t = n;
        }
        if first.is_none() {
            // Clockwise from the start (only reached next to the box hull).
            t = start;
            guard = 0;
            loop {
                self.tick(1)?;
                guard += 1;
                let x = self.t(t)?;
                let i = pos(x, va).ok_or(Fail::Triangulation)?;
                let (b, c) = (x[(i + 1) % 3], x[(i + 2) % 3]);
                if self.orient(va, b, vb)? == Ordering::Greater && self.orient(va, c, vb)? == Ordering::Less {
                    first = Some((t, b, c));
                    break;
                }
                let n = self.nb(t)?[(i + 2) % 3];
                if n == NONE || n == start || guard > self.pts.len() + 8 {
                    break;
                }
                t = n;
            }
        }
        let Some((mut t, mut x_r, mut y_l)) = first else { return Err(Fail::Triangulation) };
        let mut out = Vec::new();
        loop {
            self.tick(1)?;
            if self.is_marked(x_r, y_l)? {
                return Err(Fail::SelfIntersectingBoundary);
            }
            out.push((x_r, y_l));
            let n = self.across(t, x_r, y_l)?;
            if n == NONE {
                return Err(Fail::Triangulation);
            }
            let y = self.t(n)?;
            let z = y[self.edge_ix(n, x_r, y_l)?];
            if z == vb {
                return Ok(Some(out));
            }
            match self.orient(va, vb, z)? {
                Ordering::Equal => return Err(Fail::SelfIntersectingBoundary),
                Ordering::Less => x_r = z,
                Ordering::Greater => y_l = z,
            }
            t = n;
        }
    }

    /// Recovers the boundary segment `va -> vb` (Sloan) and restores constrained Delaunay.
    fn recover(&mut self, va: u32, vb: u32) -> Result<(), Fail> {
        let Some(cross) = self.crossing(va, vb)? else {
            if self.mark(va, vb)? {
                return Ok(());
            }
            return Err(Fail::Triangulation);
        };
        let mut queue: VecDeque<(u32, u32)> = cross.into_iter().collect();
        let mut fresh: Vec<(u32, u32)> = Vec::new();
        let mut stall = 0usize;
        while let Some((u, w)) = queue.pop_front() {
            self.tick(4)?;
            let Some((t, n, [a, b, c, d])) = self.quad(u, w)? else { return Err(Fail::Triangulation) };
            let convex = self.orient(a, b, d)? == Ordering::Greater && self.orient(a, d, c)? == Ordering::Greater;
            if !convex {
                queue.push_back((u, w));
                stall += 1;
                if stall > queue.len() + 1 {
                    // Every remaining quadrilateral is non-convex: Sloan's argument says this
                    // cannot happen for a segment between two vertices; fail closed.
                    return Err(Fail::Triangulation);
                }
                continue;
            }
            stall = 0;
            self.flip(t, n, a, b, c, d)?;
            if self.crosses(a, d, va, vb)? {
                queue.push_back((a, d));
            } else {
                fresh.push((a, d));
            }
        }
        if !self.mark(va, vb)? {
            return Err(Fail::Triangulation);
        }
        // Constrained Delaunay restoration of the new edges.
        let mut changed = true;
        while changed {
            changed = false;
            for k in 0..fresh.len() {
                self.tick(4)?;
                let Some(&(u, w)) = fresh.get(k) else { continue };
                if (u == va && w == vb) || (u == vb && w == va) {
                    continue;
                }
                let Some((t, n, [a, b, c, d])) = self.quad(u, w)? else { continue };
                let i = self.edge_ix(t, b, c)?;
                if self.cn(t)?[i] {
                    continue;
                }
                if self.incircle(a, b, c, d)? == Ordering::Greater {
                    self.flip(t, n, a, b, c, d)?;
                    if let Some(slot) = fresh.get_mut(k) {
                        *slot = (a, d);
                    }
                    changed = true;
                }
            }
        }
        Ok(())
    }

    /// Parity of boundary segments crossed from the box corner, per triangle (1: inside).
    fn parity(&mut self) -> Result<Vec<u8>, Fail> {
        let mut par = vec![2u8; self.tri.len()];
        let start = *self.vt.first().ok_or(Fail::Triangulation)?;
        if let Some(s) = par.get_mut(start as usize) {
            *s = 0;
        }
        let mut queue = VecDeque::from([start]);
        while let Some(t) = queue.pop_front() {
            self.tick(1)?;
            let pt = *par.get(t as usize).ok_or(Fail::Triangulation)?;
            let nb = self.nb(t)?;
            let cn = self.cn(t)?;
            for (&n, &c) in nb.iter().zip(&cn) {
                if n == NONE {
                    continue;
                }
                let want = pt ^ u8::from(c);
                let slot = par.get_mut(n as usize).ok_or(Fail::Triangulation)?;
                if *slot == 2 {
                    *slot = want;
                    queue.push_back(n);
                } else if *slot != want {
                    return Err(Fail::SelfIntersectingBoundary);
                }
            }
        }
        if par.contains(&2) {
            return Err(Fail::Triangulation);
        }
        Ok(par)
    }
}

// ---------------------------------------------------------------- boundary polygons

#[derive(Clone, Copy)]
struct BPt {
    ix: u64,
    uv: [f64; 2],
    /// Coedge part and sample position the point last stood for.
    tag: (usize, usize),
}

struct Part {
    cx: CoedgeIx,
    edge: usize,
    pts: Vec<(u64, [f64; 2])>,
}

/// Same vertex index and uv within [`JOIN_REL`] relative per coordinate (the rounding gap
/// between a closed edge's two ends, or between two pcurves at a joint).
fn same(a: &BPt, ix: u64, uv: [f64; 2]) -> bool {
    a.ix == ix && (0..2).all(|i| abs(a.uv[i] - uv[i]) <= JOIN_REL * larger(1.0, larger(abs(a.uv[i]), abs(uv[i]))))
}

/// Lower end of each parameter domain (0 for the analytic angles).
fn lower(s: Surf<'_>) -> [f64; 2] {
    match s {
        Surf::A(_) => [0.0, 0.0],
        Surf::N(n) => {
            let ((u0, _), (v0, _)) = n.domain();
            [u0, v0]
        }
    }
}

fn on_period_line(pts: &[(u64, [f64; 2])], p: usize, period: f64, lo: f64) -> bool {
    pts.iter().all(|(_, q)| {
        let r = (q[p] - lo) / period;
        let k = (r + 0.5).floor();
        let d = (q[p] - lo) - k * period;
        k.is_finite() && abs(d) <= PERIOD_LINE_REL * period
    })
}

/// The loops of the face as polygons (see the module docs, rule 3), with for every segment
/// `m -> m + 1` (cyclic) whether it is a TESS.EDGE segment.
/// One loop's points and, per point `m`, whether the segment ending at `m` (from `m - 1`,
/// cyclically) is a TESS.EDGE segment.
type Poly = (Vec<BPt>, Vec<bool>);

fn polygons(
    body: &Body,
    edges: &EdgeTess,
    face: FaceIx,
    s: Surf<'_>,
    reversed: bool,
    notes: &mut Vec<FaceNote>,
) -> Result<Vec<Poly>, Fail> {
    let f = body.face(face).ok_or(Fail::UnknownFace)?;
    let per = s.periods();
    let periodic: Vec<usize> = (0..2).filter(|&i| per[i].is_some()).collect();
    let mut loops: Vec<(LoopIx, Vec<Part>)> = Vec::with_capacity(f.loops().len());
    for &lx in f.loops() {
        let lp = body.r#loop(lx).ok_or(Fail::Mismatch)?;
        let mut parts: Vec<Part> = Vec::with_capacity(lp.coedges().len());
        let mut prev_end: Option<[f64; 2]> = None;
        for &cx in lp.coedges() {
            let cu = edges.coedges.get(cx.index()).ok_or(Fail::Mismatch)?;
            if cu.coedge != cx {
                return Err(Fail::Mismatch);
            }
            let uv = cu.uv.as_ref().map_err(|e| Fail::Uv { coedge: cx, error: *e })?;
            if uv.len() != cu.vertex_ix.len() || uv.len() < 2 {
                return Err(Fail::Mismatch);
            }
            let edge = body.coedge(cx).ok_or(Fail::Mismatch)?.edge().index();
            let mut shift = [0.0f64; 2];
            if let (Some(e), Some(st)) = (prev_end, uv.first()) {
                for &i in &periodic {
                    if let Some(pp) = per[i] {
                        let k = round_k((st[i] - e[i]) / pp)
                            .ok_or(Fail::Trim(TrimError::Undecidable(Undecidable::ChartExtent)))?;
                        if k != 0 {
                            shift[i] = (0 - k) as f64 * pp;
                        }
                    }
                }
            }
            let mut pts = Vec::with_capacity(uv.len());
            for (q, &ix) in uv.iter().zip(&cu.vertex_ix) {
                let w = [q[0] + shift[0], q[1] + shift[1]];
                if !(w[0].is_finite() && w[1].is_finite()) {
                    return Err(Fail::Trim(TrimError::Undecidable(Undecidable::NonFinite { coedge: cx })));
                }
                if ix >= edges.points.len() as u64 {
                    return Err(Fail::Mismatch);
                }
                pts.push((ix, w));
            }
            prev_end = pts.last().map(|x| x.1);
            parts.push(Part { cx, edge, pts });
        }
        loops.push((lx, parts));
    }
    // Seam lift (one periodic direction): the second use of an edge whose uses coincide on a
    // period line goes one period to the material side (GEO.CAD.TOPO.TRIM's rule).
    if let ([p], Some(period)) = (periodic.as_slice(), periodic.first().and_then(|&i| per[i])) {
        let p = *p;
        let n = 1 - p;
        let lo = lower(s)[p];
        let mut uses: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
        for (j, (_, parts)) in loops.iter().enumerate() {
            for (k, part) in parts.iter().enumerate() {
                uses.entry(part.edge).or_default().push((j, k));
            }
        }
        for list in uses.values() {
            let [(ja, ka), (jb, kb)] = list.as_slice() else { continue };
            let (Some(pa), Some(pb)) =
                (loops.get(*ja).and_then(|l| l.1.get(*ka)), loops.get(*jb).and_then(|l| l.1.get(*kb)))
            else {
                continue;
            };
            let (Some(a0), Some(a1), Some(b1)) = (pa.pts.first(), pa.pts.last(), pb.pts.last()) else { continue };
            let apart = round_k((a0.1[p] - b1.1[p]) / period)
                .ok_or(Fail::Trim(TrimError::Undecidable(Undecidable::ChartExtent)))?
                != 0;
            if apart || !on_period_line(&pa.pts, p, period, lo) {
                continue;
            }
            let dn = a1.1[n] - a0.1[n];
            if dn == 0.0 {
                // GEO.CAD.TOPO.TRIM refuses the same seam, so the face never gets here.
                return Err(Fail::Trim(TrimError::Undecidable(Undecidable::SeamCoincident { coedge: pb.cx })));
            }
            let towards_plus = if p == 0 { dn < 0.0 } else { dn > 0.0 };
            let lift = if towards_plus != reversed { period } else { 0.0 - period };
            if let Some(part) = loops.get_mut(*jb).and_then(|l| l.1.get_mut(*kb)) {
                for q in part.pts.iter_mut() {
                    q.1[p] += lift;
                }
            }
        }
    }
    // Flatten into polygons.
    let mut out = Vec::with_capacity(loops.len());
    let mut zero = 0usize;
    for (lx, parts) in &loops {
        let mut poly: Vec<BPt> = Vec::new();
        let mut kinds: Vec<bool> = Vec::new();
        for (pi, part) in parts.iter().enumerate() {
            for (si, &(ix, uv)) in part.pts.iter().enumerate() {
                if let Some(last) = poly.last_mut() {
                    if same(last, ix, uv) {
                        if last.tag.0 == pi && si > 0 {
                            zero += 1;
                        }
                        last.tag = (pi, si);
                        continue;
                    }
                }
                let kind = match poly.last() {
                    Some(prev) => prev.tag.0 == pi && prev.tag.1 + 1 == si,
                    None => false,
                };
                poly.push(BPt { ix, uv, tag: (pi, si) });
                kinds.push(kind);
            }
        }
        // Closure: the last point is the first again, or a connector closes the loop.
        if poly.len() >= 2 {
            if let (Some(first), Some(last)) = (poly.first().copied(), poly.last().copied()) {
                if same(&first, last.ix, last.uv) {
                    let k = kinds.pop().unwrap_or(false);
                    poly.pop();
                    if let Some(k0) = kinds.first_mut() {
                        *k0 = k;
                    }
                }
            }
        }
        if poly.len() < 3 {
            return Err(Fail::DegenerateLoop { r#loop: *lx });
        }
        out.push((poly, kinds));
    }
    if zero > 0 {
        notes.push(FaceNote::ZeroLengthSegments { count: zero });
    }
    Ok(out)
}

// ---------------------------------------------------------------- the face

/// Meshes face `face` of `body` (module docs). `pcurves` must be
/// [`derive_pcurves`](crate::derive_pcurves) of this body and `edges` its
/// [`tessellate_edges`](super::edge::tessellate_edges) with those pcurves.
pub fn mesh_face(
    body: &Body,
    pcurves: &Pcurves,
    edges: &EdgeTess,
    face: FaceIx,
    params: &FaceMeshParams,
) -> Result<FaceMesh, FaceFailed> {
    let id = body.face(face).map(|f| f.id().clone());
    run(body, pcurves, edges, face, params).map_err(|reason| FaceFailed { face, id, reason })
}

fn run(
    body: &Body,
    pcurves: &Pcurves,
    edges: &EdgeTess,
    face: FaceIx,
    params: &FaceMeshParams,
) -> Result<FaceMesh, Fail> {
    params.check()?;
    let f = body.face(face).ok_or(Fail::UnknownFace)?;
    if pcurves.curves.len() != body.coedges().len()
        || pcurves.charts.len() != body.faces().len()
        || edges.coedges.len() != body.coedges().len()
        || edges.edges.len() != body.edges().len()
    {
        return Err(Fail::Mismatch);
    }
    if f.loops().is_empty() {
        return Err(Fail::NoLoops);
    }
    let trim = TrimIndex::build(body, pcurves, face).map_err(Fail::Trim)?;
    if let Some(u) = trim.undecidable() {
        return Err(Fail::Trim(TrimError::Undecidable(u)));
    }
    let s = Surf::of(f.surface()).ok_or(Fail::SurfaceEval)?;
    let chart = pcurves.charts.get(face.index()).ok_or(Fail::Mismatch)?;
    for (j, &lx) in f.loops().iter().enumerate() {
        match chart.loop_periods.get(j) {
            Some(Some([0, 0])) => {}
            Some(Some(_)) => return Err(Fail::WindingLoop { r#loop: lx }),
            _ => return Err(Fail::Trim(TrimError::Undecidable(Undecidable::IncompleteLoop { r#loop: lx }))),
        }
    }
    let reversed = f.sense() == Sense::Reversed;
    let mut notes: Vec<FaceNote> = Vec::new();
    let polys = polygons(body, edges, face, s, reversed, &mut notes)?;

    // Boundary list, duplicates refused.
    let mut bpts: Vec<BPt> = Vec::new();
    let mut segs: Vec<(usize, usize, bool)> = Vec::new();
    for (poly, kinds) in &polys {
        let base = bpts.len();
        let n = poly.len();
        for m in 0..n {
            let kind = kinds.get((m + 1) % n).copied().unwrap_or(false);
            segs.push((base + m, base + (m + 1) % n, kind));
        }
        bpts.extend_from_slice(poly);
    }
    let mut order: Vec<usize> = (0..bpts.len()).collect();
    let key = |i: &usize| bpts.get(*i).map(|b| (b.uv[0], b.uv[1]));
    order.sort_by(|a, b| match (key(a), key(b)) {
        (Some(x), Some(y)) => x.0.total_cmp(&y.0).then(x.1.total_cmp(&y.1)),
        _ => Ordering::Equal,
    });
    for w in order.windows(2) {
        if let [a, b] = w {
            if let (Some(x), Some(y)) = (key(a), key(b)) {
                if x.0 == y.0 && x.1 == y.1 {
                    return Err(Fail::SelfIntersectingBoundary);
                }
            }
        }
    }

    // Metric chart.
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for b in &bpts {
        for ((l, h), &x) in lo.iter_mut().zip(hi.iter_mut()).zip(&b.uv) {
            if x < *l {
                *l = x;
            }
            if x > *h {
                *h = x;
            }
        }
    }
    let centre = [lo[0] * 0.5 + hi[0] * 0.5, lo[1] * 0.5 + hi[1] * 0.5];
    let (_, su_v, sv_v) = eval1(s, centre)?;
    let su = norm3(su_v).and_then(pow2_near).ok_or(Fail::MetricDegenerate)?;
    let sv = norm3(sv_v).and_then(pow2_near).ok_or(Fail::MetricDegenerate)?;
    let scale = |uv: [f64; 2]| -> Result<[f64; 2], Fail> {
        let x = [uv[0] * su, uv[1] * sv];
        let back_ok = (x[0] / su).to_bits() == uv[0].to_bits() && (x[1] / sv).to_bits() == uv[1].to_bits();
        if x[0].is_finite() && x[1].is_finite() && back_ok {
            Ok(x)
        } else {
            Err(Fail::MetricDegenerate)
        }
    };
    let mut bx: Vec<[f64; 2]> = Vec::with_capacity(bpts.len());
    for b in &bpts {
        bx.push(scale(b.uv)?);
    }
    let (xlo, xhi) = (scale(lo)?, scale(hi)?);

    // Seeds.
    let mut work = 0u64;
    let mut kappa = 0.0f64;
    let mut skipped = 0usize;
    let g = CURVATURE_GRID;
    for j in 0..g {
        for i in 0..g {
            let u = lo[0] + ((hi[0] - lo[0]) * i as f64) / (g - 1) as f64;
            let v = lo[1] + ((hi[1] - lo[1]) * j as f64) / (g - 1) as f64;
            match kappa_at(s, [u, v]) {
                Some(k) => kappa = larger(kappa, k),
                None => skipped += 1,
            }
        }
    }
    if skipped > 0 {
        notes.push(FaceNote::CurvatureSamplesSkipped { count: skipped });
    }
    let (w, h_box) = (xhi[0] - xlo[0], xhi[1] - xlo[1]);
    let mut report = SeedReport { kappa, ..SeedReport::default() };
    let mut seeds: Vec<[f64; 2]> = Vec::new();
    if kappa > 0.0 {
        let q = (8.0 * params.chordal_m) / kappa;
        let wanted = fid_num::f::sqrt(q).map_err(|_| Fail::Budget { what: "seed spacing" })?;
        let mut h = wanted;
        let (nx, ny) = loop {
            if !(h.is_finite() && h > 0.0) {
                return Err(Fail::Budget { what: "seed spacing" });
            }
            let fx = (w / h).ceil();
            let fy = (h_box / h).ceil();
            if !(fx.is_finite() && fy.is_finite()) || fx > MAX_CELLS_PER_DIM || fy > MAX_CELLS_PER_DIM {
                h *= WIDEN;
                continue;
            }
            let (nx, ny) = (fx as usize, fy as usize);
            let count = nx.saturating_sub(1).saturating_mul(ny.saturating_sub(1));
            if count <= params.max_seeds {
                break (nx, ny);
            }
            h *= WIDEN;
        };
        if h.to_bits() != wanted.to_bits() {
            notes.push(FaceNote::SeedSpacingWidened { wanted_m: wanted, used_m: h });
        }
        if nx >= 2 && ny >= 2 {
            report.spacing_m = Some(h);
            let (hx, hy) = (w / nx as f64, h_box / ny as f64);
            let r = SEED_CLEARANCE * if hx < hy { hx } else { hy };
            // Buckets of the seed cells: every segment registered in the cells its box,
            // grown by r, overlaps.
            let cell = |x: f64, lo: f64, step: f64, n: usize| -> usize {
                let c = ((x - lo) / step).floor();
                if c.is_nan() || c < 0.0 {
                    0
                } else if c >= n as f64 {
                    n - 1
                } else {
                    c as usize
                }
            };
            let reg_cap = REG_PER_CELL.saturating_mul(nx).saturating_mul(ny);
            let mut reg: Vec<(usize, u32)> = Vec::new();
            for (k, &(a, b, _)) in segs.iter().enumerate() {
                let (Some(pa), Some(pb)) = (bx.get(a), bx.get(b)) else { return Err(Fail::Triangulation) };
                let (x0, x1) = if pa[0] < pb[0] { (pa[0], pb[0]) } else { (pb[0], pa[0]) };
                let (y0, y1) = if pa[1] < pb[1] { (pa[1], pb[1]) } else { (pb[1], pa[1]) };
                let (i0, i1) = (cell(x0 - r, xlo[0], hx, nx), cell(x1 + r, xlo[0], hx, nx));
                let (j0, j1) = (cell(y0 - r, xlo[1], hy, ny), cell(y1 + r, xlo[1], hy, ny));
                let sk = u32::try_from(k).map_err(|_| Fail::Budget { what: "segments" })?;
                for jj in j0..=j1 {
                    for ii in i0..=i1 {
                        spend(&mut work, 1, params.max_work)?;
                        if reg.len() >= reg_cap {
                            return Err(Fail::Budget { what: "buckets" });
                        }
                        reg.push((jj * nx + ii, sk));
                    }
                }
            }
            reg.sort_unstable();
            let first_of = |c: usize| reg.partition_point(|&(x, _)| x < c);
            for jy in 1..ny {
                for ix in 1..nx {
                    let x = xlo[0] + (w * ix as f64) / nx as f64;
                    let y = xlo[1] + (h_box * jy as f64) / ny as f64;
                    report.planned += 1;
                    let mut near = false;
                    'cells: for cj in [jy - 1, jy] {
                        for ci in [ix - 1, ix] {
                            let c = cj * nx + ci;
                            let mut k = first_of(c);
                            while let Some(&(cc, sg)) = reg.get(k) {
                                if cc != c {
                                    break;
                                }
                                spend(&mut work, 1, params.max_work)?;
                                if let Some(&(a, b, _)) = segs.get(sg as usize) {
                                    if let (Some(pa), Some(pb)) = (bx.get(a), bx.get(b)) {
                                        if seg_dist2([x, y], *pa, *pb) < r {
                                            near = true;
                                            break 'cells;
                                        }
                                    }
                                }
                                k += 1;
                            }
                        }
                    }
                    if near {
                        report.dropped_near_boundary += 1;
                    } else {
                        seeds.push([x, y]);
                    }
                }
            }
        }
    }

    // Triangulation.
    let mut blo = xlo;
    let mut bhi = xhi;
    for q in &seeds {
        for ((l, h), &x) in blo.iter_mut().zip(bhi.iter_mut()).zip(q) {
            if x < *l {
                *l = x;
            }
            if x > *h {
                *h = x;
            }
        }
    }
    let span = larger(larger(bhi[0] - blo[0], bhi[1] - blo[1]), larger(abs(blo[0]), abs(bhi[1])));
    let m = if span > 0.0 { span } else { 1.0 };
    let corners =
        [[blo[0] - m, blo[1] - m], [bhi[0] + m, blo[1] - m], [bhi[0] + m, bhi[1] + m], [blo[0] - m, bhi[1] + m]];
    if !corners.iter().all(|c| c[0].is_finite() && c[1].is_finite()) {
        return Err(Fail::MetricDegenerate);
    }
    let n_all = bx.len() + seeds.len();
    let mut cdt = Cdt::new(corners, n_all, params.max_work)?;
    cdt.tick(work)?;
    cdt.pts.extend_from_slice(&bx);
    cdt.pts.extend_from_slice(&seeds);
    cdt.vt.resize(cdt.pts.len(), 0);
    let first_seed = 4 + bx.len();
    let n_pts = u32::try_from(cdt.pts.len()).map_err(|_| Fail::Budget { what: "points" })?;
    for v in 4..n_pts {
        cdt.insert(v)?;
    }
    for &(a, b, _) in &segs {
        let (a, b) = (u32::try_from(a + 4), u32::try_from(b + 4));
        let (Ok(a), Ok(b)) = (a, b) else { return Err(Fail::Budget { what: "points" }) };
        cdt.recover(a, b)?;
    }
    let par = cdt.parity()?;

    // Output.
    let mut kept: Vec<[u32; 3]> = Vec::new();
    let mut pole = 0usize;
    for (t, x) in cdt.tri.iter().enumerate() {
        if par.get(t) != Some(&1) {
            continue;
        }
        if x.iter().any(|&v| v < 4) {
            return Err(Fail::Triangulation);
        }
        let shared = |v: u32| -> Option<u64> {
            let v = v as usize;
            if v < first_seed {
                v.checked_sub(4).and_then(|k| bpts.get(k)).map(|b| b.ix)
            } else {
                None
            }
        };
        let ixs = [shared(x[0]), shared(x[1]), shared(x[2])];
        let dup = (0..3).any(|k| matches!((ixs[k], ixs[(k + 1) % 3]), (Some(a), Some(b)) if a == b));
        if dup {
            pole += 1;
            continue;
        }
        kept.push(if reversed { [x[0], x[2], x[1]] } else { *x });
    }
    if pole > 0 {
        notes.push(FaceNote::PoleTrianglesDropped { count: pole });
    }

    // Vertices used, in point order.
    let mut used = vec![false; cdt.pts.len()];
    for x in &kept {
        for &v in x {
            if let Some(u) = used.get_mut(v as usize) {
                *u = true;
            }
        }
    }
    let mut number = vec![NONE as u64; cdt.pts.len()];
    let mut verts: Vec<VertexRef> = Vec::new();
    let mut xyz: Vec<[f64; 3]> = Vec::new();
    let mut checks = FaceChecks::default();
    for (v, &u) in used.iter().enumerate() {
        if !u {
            continue;
        }
        let vr = if v < first_seed {
            let b = v.checked_sub(4).and_then(|k| bpts.get(k)).ok_or(Fail::Triangulation)?;
            let p = *edges.points.get(usize::try_from(b.ix).map_err(|_| Fail::Mismatch)?).ok_or(Fail::Mismatch)?;
            xyz.push(p);
            VertexRef::Boundary { index: b.ix, uv: b.uv }
        } else {
            let q = cdt.pts.get(v).ok_or(Fail::Triangulation)?;
            let uv = [q[0] / su, q[1] / sv];
            let p = s.point(uv).map_err(|_| Fail::SurfaceEval)?;
            if !p.iter().all(|c| c.is_finite()) {
                return Err(Fail::SurfaceEval);
            }
            checks.interior_vertices += 1;
            report.used += 1;
            xyz.push(p);
            VertexRef::Interior { uv, xyz: p }
        };
        if let Some(slot) = number.get_mut(v) {
            *slot = verts.len() as u64;
        }
        verts.push(vr);
    }
    let sign = if reversed { -1.0 } else { 1.0 };
    let mut tris: Vec<[u64; 3]> = Vec::with_capacity(kept.len());
    let mut edge_list: Vec<(u32, u32)> = Vec::with_capacity(3 * kept.len());
    for x in &kept {
        cdt.tick(u64::try_from(trim.segments().len()).unwrap_or(u64::MAX).saturating_add(4))?;
        let mut t = [0u64; 3];
        let mut uvs = [[0.0f64; 2]; 3];
        let mut ps = [[0.0f64; 3]; 3];
        for (k, &v) in x.iter().enumerate() {
            let nmb = *number.get(v as usize).ok_or(Fail::Triangulation)?;
            let at = usize::try_from(nmb).map_err(|_| Fail::Triangulation)?;
            let vr = verts.get(at).ok_or(Fail::Triangulation)?;
            t[k] = nmb;
            uvs[k] = vr.uv();
            ps[k] = *xyz.get(at).ok_or(Fail::Triangulation)?;
        }
        let cu = [(uvs[0][0] + uvs[1][0]) + uvs[2][0], (uvs[0][1] + uvs[1][1]) + uvs[2][1]];
        let c = [cu[0] / 3.0, cu[1] / 3.0];
        match classify_uv(&trim, c[0], c[1], params.trim_tol_m).map_err(Fail::Trim)? {
            TrimClass::Inside => checks.centroids_inside += 1,
            class => return Err(Fail::CentroidNotInside { class }),
        }
        let (_, dsu, dsv) = eval1(s, c)?;
        let nf = cross(dsu, dsv);
        let nf = [sign * nf[0], sign * nf[1], sign * nf[2]];
        let nt = cross(sub3(ps[1], ps[0]), sub3(ps[2], ps[0]));
        let (Some(lf), Some(lt)) = (norm3(nf), norm3(nt)) else { return Err(Fail::OrientationMismatch) };
        let agree = dot3(nt, nf);
        if agree.is_nan() || agree <= ORIENT_MARGIN * (lt * lf) {
            return Err(Fail::OrientationMismatch);
        }
        checks.orientations += 1;
        for k in 0..3 {
            let (a, b) = (x[k], x[(k + 1) % 3]);
            edge_list.push(if a < b { (a, b) } else { (b, a) });
        }
        // Start at the smallest vertex number, orientation kept.
        let r = if t[1] < t[0] && t[1] < t[2] {
            1
        } else if t[2] < t[0] && t[2] < t[1] {
            2
        } else {
            0
        };
        tris.push([t[r], t[(r + 1) % 3], t[(r + 2) % 3]]);
    }
    tris.sort_unstable();
    edge_list.sort_unstable();
    for &(a, b, kind) in &segs {
        if !kind {
            continue;
        }
        let (a, b) = (a as u32 + 4, b as u32 + 4);
        let e = if a < b { (a, b) } else { (b, a) };
        let lo_ix = edge_list.partition_point(|x| *x < e);
        let hi_ix = edge_list.partition_point(|x| *x <= e);
        if hi_ix - lo_ix != 1 {
            return Err(Fail::BoundaryNotConforming);
        }
        checks.boundary_segments += 1;
    }
    if tris.is_empty() {
        // Only reachable for a face whose every segment merged away: no mesh, with a reason.
        return Err(Fail::Triangulation);
    }
    Ok(FaceMesh { face: f.id().clone(), face_ix: face, verts, tris, notes, checks, seeds: report, metric: [su, sv] })
}
