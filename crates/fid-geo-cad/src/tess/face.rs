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
//!    [`FaceFailReason::NoLoops`], unless it is a sphere: that is cut open between its poles (rule 3a).
//! 2. **Trimming.** [`TrimIndex::build`] of the face; an undecidable face (for example a torus
//!    whose seams make it doubly periodic, `Undecidable::DoublyPeriodicSeam`) fails with
//!    [`FaceFailReason::Trim`] before anything is meshed, because REQ-003 needs every centroid
//!    classified.
//! 3. **Boundary polygons.** Loops in face order, coedges in loop order, each coedge's samples
//!    in its own direction ([`CoedgeUv`](super::edge::CoedgeUv)): a mesh point is a shared
//!    vertex index plus its uv. A coedge without uv is [`FaceFailReason::Uv`]. On a face with one
//!    periodic direction every coedge is moved by the whole periods GEO.CAD.TOPO.TRIM gave it (its
//!    neighbour's copy, a half turn at a pole or an apex to the material side, and the seam
//!    lifts: the second use of an edge whose two uses coincide on a period line, a sphere's
//!    meridian or a cone's side line up to its apex, goes one period to the material side); with
//!    two, each coedge after the first by `-round((s - e) / P) P` (`s` its first uv, `e` the
//!    previous coedge's last uv). Consecutive points with the
//!    same vertex index are one point, the first one's uv kept (coedge joints, loop closure), when their uv
//!    agree within [`JOIN_REL`] relative per coordinate (a closed edge's two ends differ by rounding), or
//!    when the way between them on the surface is no longer than their distances from that
//!    vertex and [`JOIN_M`]: curves of a file end beside their vertex, not on it. A way of more than
//!    [`JOIN_BOX`] of the chart box of the face is no such gap but the line of a pole or a
//!    collapsed side. Any other pair of points with the same uv is
//!    [`FaceFailReason::SelfIntersectingBoundary`] (a pinch), except along a slit, an edge the
//!    face uses twice in the same chart copy: its two sides are the same vertices, and the
//!    face lies on both sides of it, and except where two loops touch at a vertex. Consecutive points with different uv are joined by a segment: a
//!    TESS.EDGE segment when they are consecutive samples of one coedge, else a connector
//!    (a pole of a sphere, a joint whose two pcurves disagree). A loop with fewer than three
//!    distinct points is [`FaceFailReason::DegenerateLoop`].
//!
//!    3a. **Periodic faces** (`tess::cut`). At a pole or an apex a loop goes on along the pole's line
//!    towards the material side (`-u` when the material lies below it), a period more or less
//!    than TRIM's chart has it. If then a loop winds a period, or the loops bound no polygon
//!    that holds the face (a clockwise loop alone, a hole in another copy than its outer loop),
//!    the face is cut open along chart lines into one polygon. The points of a cut are new
//!    points `S(u, v)`, once for each side ([`FaceMesh::twins`]), at the seed spacing, and each
//!    of its segments is checked to be an edge of exactly one triangle on each side. A face that
//!    cannot be cut is [`FaceFailReason::Cut`].
//!
//!    3b. **Another axis.** Near a pole a straight line of the chart is far from the short way
//!    between two samples. When the face of a sphere fails a check of rules 3a, 6 or 8, it is
//!    meshed once more in the chart of the same sphere about that one of twelve other axes whose
//!    poles keep farthest from the boundary ([`FaceNote::ChartTurned`]), with the same checks and
//!    with a work bound of its own. Vertices are still given in the face's own chart, each in
//!    `[0, 2 pi)`. When that fails too, the first reason is returned.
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
//!    `kappa = 0` (a plane) gives no seeds. `t` (`chordal_m`) only sets this seed spacing; what
//!    the mesh is held to is rule 9. The metric box `W x H` gets `nx = ceil(W / h)`,
//!    `ny = ceil(H / h)` cells and the seeds `x0 + (W i) / nx`, `y0 + (H j) / ny` for
//!    `0 < i < nx`, `0 < j < ny`, row-major (`j` outer). More than `max_seeds` seeds widens
//!    `h` by 5/4 until they fit ([`FaceNote::SeedSpacingWidened`]). A seed closer than
//!    [`SEED_CLEARANCE`] `* min(W / nx, H / ny)` to a boundary segment is dropped, so no
//!    vertex is ever inserted on a boundary segment (REQ-002). The test uses buckets of the
//!    seed cells: every segment is registered in each cell its box (grown by the clearance)
//!    overlaps, at most [`REG_PER_CELL`] `* nx * ny` registrations in all, or [`REG_LEAST`] on a
//!    face of few cells
//!    ([`FaceFailReason::Budget`] `{ what: "buckets" }` before the next one is stored). Since
//!    `(nx - 1)(ny - 1) <= max_seeds` with `nx, ny >= 2`, `nx * ny <= 4 max_seeds`, so the
//!    bucket list holds at most `4 REG_PER_CELL max_seeds` entries of 16 bytes (32 MiB at the
//!    default 2^16 seeds). On a cone whose apex belongs to the face there are no seeds, because
//!    two of them on one ruling and the apex lie on a line; there, and on a face cut open, the
//!    line of a pole or apex is divided at the columns of the seed grid.
//! 6. **Triangulation.** Four box corners (outside every loop), then the boundary points in
//!    list order, then the seeds in row-major order are inserted one at a time (walk from the
//!    last triangle, split, Lawson flips while the opposite vertex is strictly inside the
//!    circumcircle by the exact [`incircle`](super::predicates::incircle)). Then every boundary
//!    segment, loop by loop, is recovered by flipping the edges that cross it (Sloan 1993 \[unverified reference
//!    details\]); a crossed edge that is already a boundary segment, or a vertex exactly on the
//!    open segment, is [`FaceFailReason::SelfIntersectingBoundary`] (AC-4). The new edges are
//!    flipped back to constrained Delaunay.
//! 7. **Region.** Triangles are coloured by parity of boundary segments crossed from the box
//!    corner; odd parity is the face (outer loop minus holes, AC-2). Rule 3a
//!    has made the polygon the face on a periodic chart.
//! 8. **Output and checks.** A triangle with two corners on the same shared vertex index (a
//!    sphere pole: two chart points of one surface point) has zero area in 3-D and is dropped
//!    ([`FaceNote::PoleTrianglesDropped`]). Triangles are counterclockwise in uv for a `Same`
//!    face and reversed for a `Reversed` one. Then, for every triangle: its centroid
//!    `((a + b) + c) / 3` in uv must be [`TrimClass::Inside`] at `trim_tol_m`, or lie no farther from a trim
//!    curve than a boundary segment, which is straight in the chart, is from its edge: beside a curve
//!    that bows into the face by more than `trim_tol_m` a narrow triangle can lie between the two
//!    ([`FaceFailReason::CentroidNotInside`], REQ-003), and its 3-D normal
//!    `(B - A) x (C - A)` must agree with the face's outward normal `+-(S_u x S_v)` at the
//!    centroid by more than [`ORIENT_MARGIN`] times the product of their lengths
//!    ([`FaceFailReason::OrientationMismatch`]); every TESS.EDGE segment must be an edge of
//!    exactly one triangle (of two on a slit), and no two triangles may run from one point to another (the two sides
//!    of a cut being one point) ([`FaceFailReason::BoundaryNotConforming`], REQ-002). A triangle
//!    of the apex and two boundary points on one ruling (a hole with a straight side towards the
//!    apex) is collinear in 3-D and refused here.
//!    [`FaceChecks`] counts every check made. Vertices are listed boundary points first (list
//!    order), then seeds (row-major), only those a triangle uses; each triangle starts at its
//!    smallest vertex number (orientation kept) and the list is sorted, so the output does not
//!    depend on memory layout (REQ-006).
//! 9. **Distance from the surface.** On a NURBS surface this is a bound: from the control points
//!    follows how far the surface over a triangle's part of the chart gets from the plane of the
//!    triangle at most (`super::hull`), and no detail is too narrow to count. On an analytic surface,
//!    which has no details, it is a sample: the centroid and the three side midpoints of every
//!    triangle are measured in closed form, and a point between them can lie a little farther.
//!    The largest is [`FaceMesh::deviation_m`]. It may be [`FAR_CHORDS`]` * t`, or as many times
//!    the sagitta of the spacing used, where the grid of rule 5 is least curved, if `max_seeds`
//!    widened it, and twice the distance of the
//!    midpoints of the boundary segments, which the caller sampled. Beyond that the face is meshed again with seeds as much closer
//!    ([`FaceNote::SeedsCloser`]), as long as that helps. A NURBS surface is meshed again from
//!    [`NEAR_CHORDS`]` * t` on, first with the curvature at [`SPAN_PROBES`]^2 points of every knot span in
//!    rule 5. A face that stays farther away is [`FaceFailReason::FarFromSurface`]. So a triangle that
//!    runs through the inside of a part never comes out. Where only a small part of a NURBS surface is bent, as beside a
//!    pole with a large weight or at a steep fold, no even grid of seeds does, and a triangle over a fold can even look the
//!    other way. For a mesh that is refined afterwards the best attempt is then given with
//!    [`FaceNote::LeftToRefine`], and GEO.CAD.TESS.BODY holds the refined mesh to the same limit and to less than a
//!    right angle between a triangle and the surface at its corners. A face with so few points that two triangles have an edge
//!    between the same points twice is meshed again with closer seeds too.
//!
//! # Bounds
//!
//! Every walk step, flip, predicate group, bucket registration and classification counts
//! against `max_work` ([`FaceFailReason::Budget`] beyond it), so the work is bounded however
//! the caller's input is shaped; the seeds are bounded by `max_seeds`. A face with many loops has the
//! bound once more for every [`LOOPS_PER_WORK`] of them.
//!
//! # Determinism (D0, KNP-1)
//!
//! Binary64 `+ - * /` one operation at a time (no fused multiply-add, comparisons instead of
//! the float minimum and maximum), `sqrt` and `hypot` from `fid_num`, surface evaluation only
//! inside GEO.NURBS, exact predicates, vectors only, fixed insertion and recovery order.
//! Nothing panics.

use core::cmp::Ordering;
use core::fmt;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::cut::{self, Chart};
use super::edge::{EdgeTess, UvError};
use super::hull::Hull;
use super::predicates::{incircle, orient};
use crate::topo::model::{Body, CoedgeIx, FaceIx, LoopIx, Sense, TopologyId};
use crate::topo::pcurve::{hypot, larger, Pcurves, Surf, DEFAULT_TOL_M};
use crate::topo::trim::{classify_uv, TrimClass, TrimError, TrimIndex, Undecidable};
use fid_geo_nurbs::{AnalyticSurface, Surface};

/// Default bound on the interior seeds of one face: 2^16.
pub const DEFAULT_MAX_SEEDS: usize = 65_536;
/// Largest accepted `max_seeds`: 2^22.
pub const MAX_SEEDS_LIMIT: usize = 4_194_304;
/// Default work bound (walk steps, flips, predicate groups, classifications): 2^27.
pub const DEFAULT_MAX_WORK: u64 = 134_217_728;
/// A face has the work bound once more for every full number of loops like this, so that a perforated
/// sheet is not refused for its size: the work of a hole does not hang on how many there are.
pub const LOOPS_PER_WORK: u64 = 1_024;
/// Largest accepted `max_work`: 2^40.
pub const MAX_WORK_LIMIT: u64 = 1_099_511_627_776;
/// A seed closer than this fraction of the seed spacing to a boundary segment is dropped.
pub const SEED_CLEARANCE: f64 = 0.5;
/// Curvature samples per direction over the face's uv box.
pub const CURVATURE_GRID: usize = 9;
/// Relative margin of the orientation check: `2^-40`.
pub const ORIENT_MARGIN: f64 = 1.0 / 1_099_511_627_776.0;
/// Consecutive points of one vertex index closer than this (relative, per uv coordinate) are
/// one point: `2^-32`.
pub const JOIN_REL: f64 = 1.0 / 4_294_967_296.0;
/// Curves end this near to their vertex, metres: as far off as a body that is found valid may have it.
pub const JOIN_M: f64 = crate::topo::DEFAULT_VALID_TOL_M;
/// The largest gap at a vertex as a part of the chart box of the face.
pub const JOIN_BOX: f64 = 1.0 / 64.0;
/// Bucket registrations allowed per seed cell (the memory bound of the seed clearance test).
pub const REG_PER_CELL: usize = 8;
/// As many as this are always accepted (1 MiB): a small face has few cells for its boundary segments.
pub const REG_LEAST: usize = 65_536;
/// Rule 9: how many chordal tolerances a triangle may lie from the surface. A right triangle of the
/// seed grid has a circumradius of `h / sqrt 2` and stays within `kappa h^2 / 4 = 2 t`; this allows
/// one of twice that radius.
pub const FAR_CHORDS: f64 = 8.0;
/// The same for the first attempt on a NURBS surface: a sagitta for each direction of the seed grid.
pub const NEAR_CHORDS: f64 = 2.0;
/// Most points per direction at which a knot span of a NURBS surface is asked for its curvature.
pub const SPAN_PROBES: usize = 3;
/// Most times a face is meshed again with closer seeds.
const MAX_CLOSER: usize = 5;
/// Newton steps of the projection onto a NURBS surface.
const FOOT_STEPS: usize = 8;
/// Seed spacing growth when the seeds exceed `max_seeds`.
const WIDEN: f64 = 1.25;
/// Cells of the seed grid per direction above which the grid is refused (2^24).
const MAX_CELLS_PER_DIM: f64 = 16_777_216.0;
/// No triangle slot or vertex number reaches this.
pub(super) const NONE: u32 = u32::MAX;

// ---------------------------------------------------------------- public types

/// Tolerances and limits of [`mesh_face`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceMeshParams {
    /// Chordal tolerance `t`, metres; finite and positive. It sets the seed spacing
    /// `sqrt(8 t / kappa)`; the mesh can be some [`FAR_CHORDS`]` * t` from the surface (rule 9), and
    /// [`FaceMesh::deviation_m`] says how far it is. (A bound of `t` is GEO.CAD.TESS.REFINE's.)
    pub chordal_m: f64,
    /// Boundary band of the REQ-003 centroid classification, metres; finite and positive.
    pub trim_tol_m: f64,
    /// Most interior seeds, at most [`MAX_SEEDS_LIMIT`].
    pub max_seeds: usize,
    /// Work bound, 1 to [`MAX_WORK_LIMIT`], for a face with fewer loops than [`LOOPS_PER_WORK`].
    pub max_work: u64,
    /// The angular tolerance that the mesh is refined to afterwards, if it is. The refinement does not
    /// split the cuts of rule 3, so they are divided for it and for half of `chordal_m`.
    pub refined_to_rad: Option<f64>,
}

impl FaceMeshParams {
    /// These, for a mesh that GEO.CAD.TESS.REFINE brings to an angular tolerance afterwards.
    pub fn refined_to(self, angular_rad: f64) -> FaceMeshParams {
        FaceMeshParams { refined_to_rad: Some(angular_rad), ..self }
    }

    /// Checked parameters with `trim_tol_m` = [`DEFAULT_TOL_M`], [`DEFAULT_MAX_SEEDS`] and
    /// [`DEFAULT_MAX_WORK`].
    pub fn new(chordal_m: f64) -> Result<FaceMeshParams, FaceFailReason> {
        let p = FaceMeshParams {
            chordal_m,
            trim_tol_m: DEFAULT_TOL_M,
            max_seeds: DEFAULT_MAX_SEEDS,
            max_work: DEFAULT_MAX_WORK,
            refined_to_rad: None,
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
        if self.refined_to_rad.is_some_and(|a| !(a.is_finite() && a > 0.0)) {
            return Err(FaceFailReason::BadParams { what: "refined_to_rad" });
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
    /// The face has no loops and is no sphere.
    NoLoops,
    /// GEO.CAD.TOPO.TRIM could not index or decide the face.
    Trim(TrimError),
    /// The coedge has no uv samples.
    Uv { coedge: CoedgeIx, error: UvError },
    /// The loops bound no polygon of the chart and the face could not be cut open into one
    /// (module docs, rule 3a).
    Cut,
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
    /// A TESS.EDGE segment is not an edge of exactly one triangle (REQ-002), or two triangles run
    /// along one edge in the same direction.
    BoundaryNotConforming,
    /// A triangle's centroid is not classified Inside (REQ-003).
    CentroidNotInside { class: TrimClass },
    /// A triangle's normal does not agree with the face's outward normal (REQ-003).
    OrientationMismatch,
    /// A triangle lies farther from the surface than rule 9 allows, and closer seeds do not help.
    FarFromSurface { deviation_m: f64, limit_m: f64 },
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
            FaceFailReason::Cut => "Cut",
            FaceFailReason::DegenerateLoop { .. } => "DegenerateLoop",
            FaceFailReason::SelfIntersectingBoundary => "SelfIntersectingBoundary",
            FaceFailReason::SurfaceEval => "SurfaceEval",
            FaceFailReason::MetricDegenerate => "MetricDegenerate",
            FaceFailReason::Budget { .. } => "Budget",
            FaceFailReason::BoundaryNotConforming => "BoundaryNotConforming",
            FaceFailReason::CentroidNotInside { .. } => "CentroidNotInside",
            FaceFailReason::OrientationMismatch => "OrientationMismatch",
            FaceFailReason::FarFromSurface { .. } => "FarFromSurface",
            FaceFailReason::Triangulation => "Triangulation",
        }
    }
}

impl fmt::Display for FaceFailReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FaceFailReason::BadParams { what } => {
                write!(f, "face mesh parameter {what} is out of range")
            }
            FaceFailReason::Trim(e) => write!(f, "trimming: {e}"),
            FaceFailReason::Uv { coedge, error } => {
                write!(f, "coedge {} has no uv: {}", coedge.index(), error.code())
            }
            FaceFailReason::Cut => write!(f, "the face could not be cut open into one polygon of its chart"),
            FaceFailReason::DegenerateLoop { r#loop } => {
                write!(f, "loop {} has fewer than three distinct points", r#loop.index())
            }
            FaceFailReason::Budget { what } => write!(f, "face meshing exceeded its {what} bound"),
            FaceFailReason::CentroidNotInside { class } => {
                write!(f, "a triangle centroid is classified {} by the trimming", class.letter())
            }
            FaceFailReason::FarFromSurface { deviation_m, limit_m } => {
                write!(f, "a triangle lies {deviation_m:e} m from the surface, more than {limit_m:e} m")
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
    /// An interior point (a seed, a point of a cut, a pole inside the face or one of
    /// GEO.CAD.TESS.REFINE): its uv and `S(u, v)` (REQ-001). A cut point occurs once per side; see
    /// [`FaceMesh::twins`].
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
    /// The face was cut open along this many lines (rule 3a).
    CutOpen { cuts: usize },
    /// A sphere was meshed about another axis (rule 3b).
    ChartTurned,
    /// The seeds were set for this chordal tolerance, because those for `chordal_m` left triangles
    /// too far from the surface (rule 9). The same as `chordal_m` when a NURBS surface was only asked
    /// for its curvature at more places.
    SeedsCloser { chordal_m: f64 },
    /// No seeds brought the mesh of a NURBS surface as near as `limit_m` (rule 9). Only with
    /// [`FaceMeshParams::refined_to`], and then the refinement has to.
    LeftToRefine { limit_m: f64 },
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
    pub(super) face: TopologyId,
    pub(super) face_ix: FaceIx,
    pub(super) verts: Vec<VertexRef>,
    /// Where each vertex is; of a boundary point this is its shared mesh point.
    pub(super) places: Vec<[f64; 3]>,
    /// Where each vertex is in the chart of the mesh: copies of a closed surface side by side, and
    /// a sphere's other axis when it is `turned`.
    pub(super) chart: Vec<[f64; 2]>,
    /// The sphere about the axis that the chart belongs to, if that is not the face's own.
    pub(super) turned: Option<AnalyticSurface>,
    /// A number for each vertex that those at one point of the body share: the index of a boundary
    /// point, and one of the face beyond these for the sides of a cut and for the line of a pole.
    pub(super) same: Vec<u64>,
    pub(super) tris: Vec<[u64; 3]>,
    /// The triangles left out at a pole, whose two boundary points are one point in space. The refinement
    /// needs them as neighbours of the others.
    pub(super) poles: Vec<[u64; 3]>,
    pub(super) notes: Vec<FaceNote>,
    pub(super) checks: FaceChecks,
    pub(super) seeds: SeedReport,
    pub(super) metric: [f64; 2],
    pub(super) twins: Vec<[u64; 2]>,
    pub(super) deviation_m: f64,
}

impl FaceMesh {
    /// The distance between the triangles and the surface (rule 9), metres. On a NURBS surface a
    /// bound: no point of it is farther from the plane of the triangle that stands for it. On an
    /// analytic surface the largest of four samples per triangle (its centroid and the middles of its
    /// sides): what lies between them is not seen, so this is a measurement and not a bound.
    pub fn deviation_m(&self) -> f64 {
        self.deviation_m
    }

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

    /// Where each vertex is, in the order of [`FaceMesh::verts`].
    pub fn places(&self) -> &[[f64; 3]] {
        &self.places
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

    /// Pairs `[first, other]` of [`VertexRef::Interior`] vertices that are one point of the
    /// surface in two copies of the chart (rule 3a), with bit-identical `xyz`. `first` is the
    /// smallest vertex of the point; joining every pair closes the mesh along the cuts.
    /// Boundary vertices are joined by their shared index instead.
    pub fn twins(&self) -> &[[u64; 2]] {
        &self.twins
    }

    /// The power-of-two metric factors `[su, sv]` of the chart.
    pub fn metric(&self) -> [f64; 2] {
        self.metric
    }
}

// ---------------------------------------------------------------- small helpers

pub(super) type Fail = FaceFailReason;

pub(super) fn abs(x: f64) -> f64 {
    if x < 0.0 {
        -x
    } else {
        x
    }
}

pub(super) fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(super) fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub(super) fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

pub(super) fn norm3(a: [f64; 3]) -> Option<f64> {
    let n = hypot(hypot(a[0], a[1])?, a[2])?;
    n.is_finite().then_some(n)
}

/// `floor(x + 0.5)` as an integer; `None` when not finite or beyond `2^40`.
pub(super) fn round_k(x: f64) -> Option<i64> {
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
pub(super) type Derivs1 = ([f64; 3], [f64; 3], [f64; 3]);

/// The unit normal `Su x Sv`; `None` where the lines of one parameter meet in a point. Rounding leaves a
/// direction there too, and a hair beyond the apex of a cone it is the opposite one.
pub(super) fn unit_normal(s: Surf<'_>, uv: [f64; 2], metric: [f64; 2]) -> Option<[f64; 3]> {
    let (_, su, sv) = eval1(s, uv).ok()?;
    let n = cross(su, sv);
    let (len, a, b) = (norm3(n)?, norm3(su)?, norm3(sv)?);
    let point = a <= 1e-9 * metric[0] || b <= 1e-9 * metric[1];
    (!point && len > 1e-9 * (a * b)).then(|| n.map(|x| x / len))
}

/// `S`, `S_u`, `S_v` at `uv` (periodic NURBS coordinates reduced like GEO.CAD.TOPO.PCURVE).
pub(super) fn eval1(s: Surf<'_>, uv: [f64; 2]) -> Result<Derivs1, Fail> {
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

/// How far `q`, a point of a flat triangle whose place in the chart is `uv`, is from the surface;
/// infinite when that cannot be told. On a NURBS surface never less than the true distance.
fn distance(s: Surf<'_>, q: [f64; 3], uv: [f64; 2]) -> f64 {
    let n = match s {
        Surf::A(a) => return a.invert(q).map_or(f64::INFINITY, |i| i.distance),
        Surf::N(n) => n,
    };
    let ((u0, u1), (v0, v1)) = n.domain();
    let into = |x: f64, lo: f64, hi: f64| if x < lo { lo } else { smaller(x, hi) };
    let mut at = s.param(uv);
    let mut best = f64::INFINITY;
    for _ in 0..FOOT_STEPS {
        let Ok((p, su, sv)) = eval1(s, at) else { break };
        let e = sub3(q, p);
        let Some(d) = norm3(e).filter(|&d| d < best) else { break };
        let settled = best - d <= 1e-3 * d;
        best = d;
        // The step to the foot on the tangent plane.
        let (a, b, c) = (dot3(su, su), dot3(su, sv), dot3(sv, sv));
        let (x, y, det) = (dot3(e, su), dot3(e, sv), a * c - b * b);
        let step = [(x * c - y * b) / det, (y * a - x * b) / det];
        if settled || !(step[0].is_finite() && step[1].is_finite()) {
            break;
        }
        at = [into(at[0] + step[0], u0, u1), into(at[1] + step[1], v0, v1)];
    }
    best
}

/// Where the knot spans of a NURBS surface are asked for their curvature, along one parameter.
pub(super) struct Probes {
    at: Vec<f64>,
    lo: f64,
    period: Option<f64>,
}

impl Probes {
    /// For `u` and `v`; `None` on an analytic surface, which has no detail that its grid of
    /// curvatures does not show.
    fn of(s: Surf<'_>) -> Option<[Probes; 2]> {
        let Surf::N(n) = s else { return None };
        let of = |knots: &[f64], degree: usize, (lo, hi): (f64, f64), periodic: bool| {
            // A span of degree 1 has no bend inside.
            let m = if degree > 1 { SPAN_PROBES } else { 1 };
            let mut at = Vec::new();
            for w in knots.windows(2) {
                let &[a, b] = w else { continue };
                if a < b && a >= lo && b <= hi {
                    at.extend((0..m).map(|i| a + ((b - a) * (2 * i + 1) as f64) / (2 * m) as f64));
                }
            }
            Probes { at, lo, period: periodic.then_some(hi - lo) }
        };
        let (du, dv) = n.domain();
        Some([
            of(n.knots_u().as_slice(), n.degree_u(), du, n.periodic_u()),
            of(n.knots_v().as_slice(), n.degree_v(), dv, n.periodic_v()),
        ])
    }

    /// Those in `[a, b]`, on a closed surface in the copy of the chart that holds them.
    fn between(&self, a: f64, b: f64) -> Vec<f64> {
        let mut out = Vec::new();
        let first = self.period.map_or(0.0, |p| ((a - self.lo) / p).floor());
        let last = self.period.map_or(0.0, |p| ((b - self.lo) / p).floor());
        let mut copy = first;
        while copy <= last && copy - first <= 2.0 {
            let shift = self.period.map_or(0.0, |p| copy * p);
            let from = self.at.partition_point(|x| x + shift < a);
            out.extend(self.at.iter().skip(from).map(|x| x + shift).take_while(|x| *x <= b));
            copy += 1.0;
        }
        out
    }
}

pub(super) fn smaller(a: f64, b: f64) -> f64 {
    if b < a {
        b
    } else {
        a
    }
}

/// The point halfway.
fn mid<const N: usize>(a: [f64; N], b: [f64; N]) -> [f64; N] {
    core::array::from_fn(|i| 0.5 * (a[i] + b[i]))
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
pub(super) fn spend(work: &mut u64, n: u64, max: u64) -> Result<(), Fail> {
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

pub(super) struct Cdt {
    pub(super) pts: Vec<[f64; 2]>,
    pub(super) tri: Vec<[u32; 3]>,
    /// Neighbour across the edge opposite corner `i`.
    pub(super) nbr: Vec<[u32; 3]>,
    /// The edge opposite corner `i` is a boundary segment.
    pub(super) con: Vec<[bool; 3]>,
    /// A triangle incident to every vertex.
    pub(super) vt: Vec<u32>,
    pub(super) last: u32,
    pub(super) work: u64,
    pub(super) max_work: u64,
}

impl Cdt {
    pub(super) fn tick(&mut self, n: u64) -> Result<(), Fail> {
        self.work = self.work.saturating_add(n);
        if self.work > self.max_work {
            return Err(Fail::Budget { what: "max_work" });
        }
        Ok(())
    }

    fn p(&self, v: u32) -> Result<[f64; 2], Fail> {
        self.pts.get(v as usize).copied().ok_or(Fail::Triangulation)
    }

    pub(super) fn t(&self, t: u32) -> Result<[u32; 3], Fail> {
        self.tri.get(t as usize).copied().ok_or(Fail::Triangulation)
    }

    pub(super) fn nb(&self, t: u32) -> Result<[u32; 3], Fail> {
        self.nbr.get(t as usize).copied().ok_or(Fail::Triangulation)
    }

    fn cn(&self, t: u32) -> Result<[bool; 3], Fail> {
        self.con.get(t as usize).copied().ok_or(Fail::Triangulation)
    }

    pub(super) fn orient(&self, a: u32, b: u32, c: u32) -> Result<Ordering, Fail> {
        orient(self.p(a)?, self.p(b)?, self.p(c)?).ok_or(Fail::Triangulation)
    }

    pub(super) fn incircle(&self, a: u32, b: u32, c: u32, d: u32) -> Result<Ordering, Fail> {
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

    pub(super) fn set_vt(&mut self, t: u32) -> Result<(), Fail> {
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

    pub(super) fn push(&mut self, x: [u32; 3]) -> Result<u32, Fail> {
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
    pub(super) fn insert(&mut self, p: u32) -> Result<(), Fail> {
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
        let Some(t) = self.find_edge(u, w)? else {
            return Ok(None);
        };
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
        let Some(t) = self.find_edge(u, w)? else {
            return Ok(false);
        };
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
        let Some(t) = self.find_edge(u, w)? else {
            return Ok(false);
        };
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
        let Some((mut t, mut x_r, mut y_l)) = first else {
            return Err(Fail::Triangulation);
        };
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
            let Some((t, n, [a, b, c, d])) = self.quad(u, w)? else {
                return Err(Fail::Triangulation);
            };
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
        // Constrained Delaunay restoration of the new edges, pass by pass in their order. What an edge needs
        // depends on the two triangles beside it alone, so a pass leaves out the edges whose triangles are
        // the same as when they were looked at last.
        let key = |u: u32, w: u32| if u < w { (u, w) } else { (w, u) };
        let mut place: BTreeMap<(u32, u32), usize> = BTreeMap::new();
        for (k, &(u, w)) in fresh.iter().enumerate() {
            if key(u, w) != key(va, vb) {
                place.insert(key(u, w), k);
            }
        }
        let mut now: BTreeSet<usize> = place.values().copied().collect();
        let mut next = BTreeSet::new();
        loop {
            let Some(k) = now.pop_first() else {
                if next.is_empty() {
                    break;
                }
                core::mem::swap(&mut now, &mut next);
                continue;
            };
            self.tick(4)?;
            let Some(&(u, w)) = fresh.get(k) else {
                continue;
            };
            let Some((t, n, [a, b, c, d])) = self.quad(u, w)? else {
                continue;
            };
            let i = self.edge_ix(t, b, c)?;
            if self.cn(t)?[i] || self.incircle(a, b, c, d)? != Ordering::Greater {
                continue;
            }
            self.flip(t, n, a, b, c, d)?;
            if let Some(slot) = fresh.get_mut(k) {
                *slot = (a, d);
            }
            place.remove(&key(u, w));
            place.insert(key(a, d), k);
            next.insert(k);
            for (p, q) in [(a, b), (b, d), (d, c), (c, a)] {
                match place.get(&key(p, q)) {
                    Some(&m) if m > k => now.insert(m),
                    Some(&m) => next.insert(m),
                    None => false,
                };
            }
        }
        Ok(())
    }

    /// Parity of boundary segments crossed from the box corner, per triangle (1: inside).
    /// `slits` (sorted, smaller vertex first) have the face on both sides.
    fn parity(&mut self, slits: &[(u32, u32)]) -> Result<Vec<u8>, Fail> {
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
            let x = self.t(t)?;
            for (i, (&n, &c)) in nb.iter().zip(&cn).enumerate() {
                if n == NONE {
                    continue;
                }
                let (a, b) = (x[(i + 1) % 3], x[(i + 2) % 3]);
                let c = c && slits.binary_search(&if a < b { (a, b) } else { (b, a) }).is_err();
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
pub(super) struct BPt {
    pub ix: u64,
    pub uv: [f64; 2],
    /// Coedge part and sample position the point last stood for.
    pub tag: (usize, usize),
}

struct Part {
    pts: Vec<(u64, [f64; 2])>,
}

/// Which places of the chart are one vertex (rule 3).
pub(super) struct Joints<'a> {
    pub s: Surf<'a>,
    /// The mesh points of the vertices.
    pub points: &'a [[f64; 3]],
    /// The size of the chart box of the face.
    pub size: [f64; 2],
}

impl Joints<'_> {
    pub(super) fn same(&self, ix: u64, a: [f64; 2], b: [f64; 2]) -> bool {
        let gap: [f64; 2] = core::array::from_fn(|i| abs(a[i] - b[i]));
        if (0..2).all(|i| gap[i] <= JOIN_REL * larger(1.0, larger(abs(a[i]), abs(b[i])))) {
            return true;
        }
        if (0..2).any(|i| gap[i] > JOIN_BOX * self.size[i]) {
            return false;
        }
        let Some(&at) = usize::try_from(ix).ok().and_then(|i| self.points.get(i)) else { return false };
        let look = |uv: [f64; 2]| {
            let (p, su, sv) = eval1(self.s, uv).ok()?;
            Some((norm3(sub3(p, at))?, norm3(su)? * gap[0] + norm3(sv)? * gap[1]))
        };
        let (Some((da, la)), Some((db, lb))) = (look(a), look(b)) else { return false };
        larger(la, lb) <= JOIN_M + 2.0 * (da + db)
    }
}

/// One loop's points and, per point `m`, whether the segment ending at `m` (from `m - 1`,
/// cyclically) is a TESS.EDGE segment.
pub(super) type Poly = (Vec<BPt>, Vec<bool>);

/// The loops of the face as polygons (module docs, rule 3), each with the periods it winds.
fn polygons(
    body: &Body,
    edges: &EdgeTess,
    face: FaceIx,
    s: Surf<'_>,
    trim: &TrimIndex,
    notes: &mut Vec<FaceNote>,
) -> Result<Vec<(Poly, [i64; 2])>, Fail> {
    let f = body.face(face).ok_or(Fail::UnknownFace)?;
    let per = s.periods();
    let periodic: Vec<usize> = (0..2).filter(|&i| per[i].is_some()).collect();
    let mut loops: Vec<(LoopIx, Vec<Part>)> = Vec::with_capacity(f.loops().len());
    for (j, &lx) in f.loops().iter().enumerate() {
        let lp = body.r#loop(lx).ok_or(Fail::Mismatch)?;
        let mut parts: Vec<Part> = Vec::with_capacity(lp.coedges().len());
        let mut prev_end: Option<[f64; 2]> = None;
        for (k, &cx) in lp.coedges().iter().enumerate() {
            let cu = edges.coedges.get(cx.index()).ok_or(Fail::Mismatch)?;
            if cu.coedge != cx {
                return Err(Fail::Mismatch);
            }
            let uv = cu.uv.as_ref().map_err(|e| Fail::Uv { coedge: cx, error: *e })?;
            if uv.len() != cu.vertex_ix.len() || uv.len() < 2 {
                return Err(Fail::Mismatch);
            }
            let mut shift = [0.0f64; 2];
            if let ([p], Some(period)) = (periodic.as_slice(), periodic.first().and_then(|&i| per[i])) {
                // The chart copies of GEO.CAD.TOPO.TRIM, seam lifts and turns at a pole included.
                shift[*p] = trim.shift(j, k) as f64 * period;
            } else if let (Some(e), Some(st)) = (prev_end, uv.first()) {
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
            parts.push(Part { pts });
        }
        loops.push((lx, parts));
    }
    // Flatten into polygons.
    let (lo, hi) = uv_box(loops.iter().flat_map(|l| &l.1).flat_map(|p| p.pts.iter().map(|x| x.1)));
    let joints = Joints { s, points: &edges.points, size: [hi[0] - lo[0], hi[1] - lo[1]] };
    let mut out = Vec::with_capacity(loops.len());
    let mut zero = 0usize;
    for (j, (lx, parts)) in loops.iter().enumerate() {
        let mut poly: Vec<BPt> = Vec::new();
        let mut kinds: Vec<bool> = Vec::new();
        for (pi, part) in parts.iter().enumerate() {
            for (si, &(ix, uv)) in part.pts.iter().enumerate() {
                if let Some(last) = poly.last_mut() {
                    if last.ix == ix && joints.same(ix, last.uv, uv) {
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
        // Closure: the last point is the first again, as many periods on as the loop winds, or
        // a connector closes the loop.
        let wind = trim.turns(j);
        if poly.len() >= 2 {
            if let (Some(first), Some(last)) = (poly.first().copied(), poly.last().copied()) {
                let mut end = first.uv;
                for i in 0..2 {
                    if let Some(p) = per[i] {
                        end[i] += wind[i] as f64 * p;
                    }
                }
                if first.ix == last.ix && joints.same(first.ix, end, last.uv) {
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
        out.push(((poly, kinds), wind));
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
    let first = match close(body, pcurves, edges, face, params, None) {
        Err(
            reason @ (Fail::Cut
            | Fail::SelfIntersectingBoundary
            | Fail::CentroidNotInside { .. }
            | Fail::OrientationMismatch
            | Fail::FarFromSurface { .. }
            | Fail::BoundaryNotConforming),
        ) => reason,
        r => return r.map_err(|reason| FaceFailed { face, id, reason }),
    };
    // Once more about another axis (rule 3b).
    let turned = body.face(face).and_then(|f| {
        let mut chords = Vec::new();
        for &c in f.loops().iter().filter_map(|&l| body.r#loop(l)).flat_map(|l| l.coedges()) {
            for w in edges.coedges.get(c.index())?.vertex_ix.windows(2) {
                let &[a, b] = w else { continue };
                let p = |i: u64| usize::try_from(i).ok().and_then(|i| edges.points.get(i)).copied();
                chords.push([p(a)?, p(b)?]);
            }
        }
        cut::turned(Surf::of(f.surface())?, &chords)
    });
    if let Some(s) = turned {
        if let Ok(m) = close(body, pcurves, edges, face, params, Some(&s)) {
            return Ok(m);
        }
    }
    Err(FaceFailed { face, id, reason: first })
}

/// [`run`], again with closer seeds while triangles lie too far from the surface (rule 9).
fn close(
    body: &Body,
    pcurves: &Pcurves,
    edges: &EdgeTess,
    face: FaceIx,
    params: &FaceMeshParams,
    turned: Option<&AnalyticSurface>,
) -> Result<FaceMesh, Fail> {
    let mut best: Option<(FaceMesh, f64)> = None;
    let mut seeded = *params;
    let mut far = None;
    let mut last = f64::INFINITY;
    let (mut spans, mut coarse) = (false, false);
    let spline = body.face(face).is_some_and(|f| f.surface().as_nurbs().is_some());
    let mut against = false;
    for _ in 0..=MAX_CLOSER {
        let attempt =
            run(body, pcurves, edges, face, [params, &seeded], spans, turned).and_then(|(m, limit_m, bad)| {
                against = bad;
                // A triangle that looks the other way is off, too, whatever the distance says.
                let deviation_m = if bad { larger(m.deviation_m, 2.0 * limit_m) } else { m.deviation_m };
                if deviation_m <= limit_m {
                    return Ok(m);
                }
                if deviation_m.is_finite() && best.as_ref().is_none_or(|(b, _)| deviation_m < b.deviation_m) {
                    best = Some((m, limit_m));
                }
                Err(Fail::FarFromSurface { deviation_m, limit_m })
            });
        match attempt {
            Err(Fail::FarFromSurface { deviation_m, limit_m }) => {
                far = Some(Fail::FarFromSurface { deviation_m, limit_m });
                if deviation_m.is_infinite() || deviation_m > 0.75 * last {
                    break;
                }
                if spline && !spans {
                    // First only look at the curvature more closely.
                    spans = true;
                    continue;
                }
                last = deviation_m;
                seeded.chordal_m *= 0.5 * (limit_m / deviation_m);
            }
            Ok(mut m) if far.is_some() => {
                m.notes.push(FaceNote::SeedsCloser { chordal_m: seeded.chordal_m });
                return Ok(m);
            }
            // So few points that two parts of the mesh have the same corners: more of them.
            Err(Fail::BoundaryNotConforming) if far.is_none() => {
                coarse = true;
                seeded.chordal_m *= 0.25;
            }
            Ok(mut m) if coarse => {
                m.notes.push(FaceNote::SeedsCloser { chordal_m: seeded.chordal_m });
                return Ok(m);
            }
            Err(_) if best.is_some() => break,
            Err(e) if !coarse => return Err(far.unwrap_or(e)),
            Err(_) => break,
            ok => return ok,
        }
    }
    if let Some((mut m, limit_m)) = best.filter(|_| spline && params.refined_to_rad.is_some()) {
        m.notes.push(FaceNote::LeftToRefine { limit_m });
        return Ok(m);
    }
    if against {
        return Err(Fail::OrientationMismatch);
    }
    Err(far.unwrap_or(if coarse { Fail::BoundaryNotConforming } else { Fail::Triangulation }))
}

/// The edges that loops run out and back along, in the same copy of the chart.
struct Slits {
    /// For each boundary point the first one of the same place on a slit or of loops that touch, itself
    /// otherwise.
    of: Vec<usize>,
    /// Their segments as triangulation vertices, smaller first, sorted.
    edges: Vec<(u32, u32)>,
}

/// The sample segments (vertex indices, smaller first) of the edges that the face uses twice.
fn used_twice(body: &Body, edges: &EdgeTess, face: FaceIx) -> BTreeSet<(u64, u64)> {
    let mut seen = BTreeSet::new();
    let mut out = BTreeSet::new();
    let loops = body.face(face).map_or(&[][..], |f| f.loops());
    for &c in loops.iter().filter_map(|&l| body.r#loop(l)).flat_map(|l| l.coedges()) {
        let Some(e) = body.coedge(c).map(|c| c.edge()) else {
            continue;
        };
        if seen.insert(e) {
            continue;
        }
        for w in edges.coedges.get(c.index()).map_or(&[][..], |c| &c.vertex_ix[..]).windows(2) {
            if let &[a, b] = w {
                out.insert(if a < b { (a, b) } else { (b, a) });
            }
        }
    }
    out
}

/// Gives a vertex at which a polygon touches an earlier one the uv it has there.
fn touch(joints: &Joints<'_>, polys: &mut [Poly]) {
    let mut seen: BTreeMap<u64, Vec<(usize, [f64; 2])>> = BTreeMap::new();
    for (j, (poly, _)) in polys.iter_mut().enumerate() {
        for b in poly.iter_mut() {
            let old = seen.entry(b.ix).or_default();
            match old.iter().find(|o| o.0 != j && joints.same(b.ix, o.1, b.uv)) {
                Some(o) => b.uv = o.1,
                None => old.push((j, b.uv)),
            }
        }
    }
}

/// Finds the slits, whose segments are among `doubles`, and the vertices at which a polygon (`of_poly`)
/// touches an earlier one, and makes `segs` name the first side's points.
fn slits(bpts: &[BPt], of_poly: &[usize], segs: &mut [(usize, usize, bool)], doubles: &BTreeSet<(u64, u64)>) -> Slits {
    let mut out = Slits { of: (0..bpts.len()).collect(), edges: Vec::new() };
    // Zero of either sign is one place.
    let at = |i: usize| bpts.get(i).map(|b| (b.ix, b.uv.map(|x| (x + 0.0).to_bits())));
    let mut seen = BTreeMap::new();
    let double = |a: usize, b: usize| match (bpts.get(a), bpts.get(b)) {
        (Some(a), Some(b)) => doubles.contains(&if a.ix < b.ix { (a.ix, b.ix) } else { (b.ix, a.ix) }),
        _ => false,
    };
    for &(a, b, kind) in segs.iter() {
        if kind && double(a, b) {
            seen.insert((at(a), at(b)), (a, b));
        }
    }
    let mut twice = Vec::new();
    for &(a, b, kind) in segs.iter() {
        let Some(&(c, d)) = seen.get(&(at(b), at(a))).filter(|_| kind) else {
            continue;
        };
        for (x, y) in [(a, d), (b, c)] {
            let to = if x < y { x } else { y };
            for z in [x, y] {
                if let Some(o) = out.of.get_mut(z) {
                    if to < *o {
                        *o = to;
                    }
                }
            }
        }
        twice.push((a, b));
    }
    let mut places = BTreeMap::new();
    for (i, &j) in of_poly.iter().enumerate() {
        let &mut (first, poly) = places.entry(at(i)).or_insert((i, j));
        if let Some(o) = out.of.get_mut(i).filter(|o| poly != j && first < **o) {
            *o = first;
        }
    }
    // A place that a loop passes more than twice: follow to the first.
    for i in 0..out.of.len() {
        let o = out.of.get(i).copied().unwrap_or(i);
        let root = out.of.get(o).copied().unwrap_or(o);
        if let Some(x) = out.of.get_mut(i) {
            *x = root;
        }
    }
    let first = |i: usize| out.of.get(i).copied().unwrap_or(i);
    for (a, b, _) in segs.iter_mut() {
        (*a, *b) = (first(*a), first(*b));
    }
    for (a, b) in twice {
        let (a, b) = (first(a) as u32 + 4, first(b) as u32 + 4);
        out.edges.push(if a < b { (a, b) } else { (b, a) });
    }
    out.edges.sort_unstable();
    out.edges.dedup();
    out
}

/// Smallest and largest coordinates.
pub(super) fn uv_box(points: impl Iterator<Item = [f64; 2]>) -> ([f64; 2], [f64; 2]) {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for p in points {
        for ((l, h), &x) in lo.iter_mut().zip(hi.iter_mut()).zip(&p) {
            if x < *l {
                *l = x;
            }
            if x > *h {
                *h = x;
            }
        }
    }
    (lo, hi)
}

/// The metric factors of a uv box (rule 4).
pub(super) fn metric_at(s: Surf<'_>, lo: [f64; 2], hi: [f64; 2]) -> Result<[f64; 2], Fail> {
    let centre = [lo[0] * 0.5 + hi[0] * 0.5, lo[1] * 0.5 + hi[1] * 0.5];
    let (_, su_v, sv_v) = eval1(s, centre)?;
    let su = norm3(su_v).and_then(pow2_near).ok_or(Fail::MetricDegenerate)?;
    let sv = norm3(sv_v).and_then(pow2_near).ok_or(Fail::MetricDegenerate)?;
    Ok([su, sv])
}

/// The seed grid of a uv box (rule 5).
pub(super) struct SeedGrid {
    kappa: f64,
    /// The least of the samples it is the largest of.
    least: f64,
    /// Curvature samples skipped.
    skipped: usize,
    /// Spacing used and spacing wanted; `None` on a plane.
    pub spacing: Option<(f64, f64)>,
    /// Cells per direction.
    n: [usize; 2],
}

pub(super) fn seed_grid(
    s: Surf<'_>,
    lo: [f64; 2],
    hi: [f64; 2],
    metric: [f64; 2],
    params: &FaceMeshParams,
    probes: Option<&[Probes; 2]>,
) -> Result<SeedGrid, Fail> {
    let mut out = SeedGrid { kappa: 0.0, least: 0.0, skipped: 0, spacing: None, n: [1, 1] };
    let mut least = f64::INFINITY;
    let g = CURVATURE_GRID;
    for j in 0..g {
        for i in 0..g {
            let u = lo[0] + ((hi[0] - lo[0]) * i as f64) / (g - 1) as f64;
            let v = lo[1] + ((hi[1] - lo[1]) * j as f64) / (g - 1) as f64;
            match kappa_at(s, [u, v]) {
                Some(k) => {
                    out.kappa = larger(out.kappa, k);
                    least = smaller(least, k);
                }
                None => out.skipped += 1,
            }
        }
    }
    if let Some([us, vs]) = probes {
        let us = us.between(lo[0], hi[0]);
        for v in vs.between(lo[1], hi[1]) {
            for &u in &us {
                if let Some(k) = kappa_at(s, [u, v]) {
                    out.kappa = larger(out.kappa, k);
                    least = smaller(least, k);
                }
            }
        }
    }
    if out.kappa > 0.0 {
        out.least = smaller(least, out.kappa);
        let w = hi[0] * metric[0] - lo[0] * metric[0];
        let h_box = hi[1] * metric[1] - lo[1] * metric[1];
        let q = (8.0 * params.chordal_m) / out.kappa;
        let wanted = fid_num::f::sqrt(q).map_err(|_| Fail::Budget { what: "seed spacing" })?;
        let mut h = wanted;
        loop {
            if !(h.is_finite() && h > 0.0) {
                return Err(Fail::Budget { what: "seed spacing" });
            }
            let fx = (w / h).ceil();
            let fy = (h_box / h).ceil();
            if !(fx.is_finite() && fy.is_finite()) || fx > MAX_CELLS_PER_DIM || fy > MAX_CELLS_PER_DIM {
                h *= WIDEN;
                continue;
            }
            out.n = [fx as usize, fy as usize];
            if out.n[0].saturating_sub(1).saturating_mul(out.n[1].saturating_sub(1)) <= params.max_seeds {
                break;
            }
            h *= WIDEN;
        }
        out.spacing = Some((h, wanted));
    }
    Ok(out)
}

/// How far the boundary segments, straight lines of the chart, are from the edges they stand for at most.
fn bow(body: &Body, edges: &EdgeTess, face: FaceIx, s: Surf<'_>, bpts: &[BPt], segs: &[(usize, usize, bool)]) -> f64 {
    let mut most = 0.0;
    for &(a, b, _) in segs.iter().filter(|s| s.2) {
        let at = |i: usize| Some((bpts.get(i)?.uv, *edges.points.get(usize::try_from(bpts.get(i)?.ix).ok()?)?));
        let (Some((ua, pa)), Some((ub, pb))) = (at(a), at(b)) else { continue };
        for w in [0.25, 0.5, 0.75] {
            let on = |a: f64, b: f64| (1.0 - w) * a + w * b;
            let Ok(p) = s.point([on(ua[0], ub[0]), on(ua[1], ub[1])]) else { continue };
            let chord = core::array::from_fn(|i| on(pa[i], pb[i]));
            most = norm3(sub3(p, chord)).map_or(most, |d| larger(most, d));
        }
    }
    let loops = body.face(face).map_or(&[][..], |f| f.loops());
    let coedges = loops.iter().filter_map(|&l| body.r#loop(l)).flat_map(|l| l.coedges());
    let edge = coedges.filter_map(|&c| edges.edges.get(body.coedge(c)?.edge().index()));
    most + edge.map(|e| e.achieved_m).filter(|e| e.is_finite()).fold(0.0, larger)
}

/// One attempt, with how far it may be from the surface; `params` are the caller's and those the seeds are set for.
fn run(
    body: &Body,
    pcurves: &Pcurves,
    edges: &EdgeTess,
    face: FaceIx,
    [asked, params]: [&FaceMeshParams; 2],
    spans: bool,
    turned: Option<&AnalyticSurface>,
) -> Result<(FaceMesh, f64, bool), Fail> {
    asked.check()?;
    let f = body.face(face).ok_or(Fail::UnknownFace)?;
    if pcurves.curves.len() != body.coedges().len()
        || pcurves.charts.len() != body.faces().len()
        || edges.coedges.len() != body.coedges().len()
        || edges.edges.len() != body.edges().len()
    {
        return Err(Fail::Mismatch);
    }
    let ball = matches!(f.surface().as_analytic(), Some(AnalyticSurface::Sphere(_)));
    if f.loops().is_empty() && !ball {
        return Err(Fail::NoLoops);
    }
    let shares = 1 + f.loops().len() as u64 / LOOPS_PER_WORK;
    let params = &FaceMeshParams { max_work: params.max_work.saturating_mul(shares), ..*params };
    let trim = TrimIndex::build(body, pcurves, face).map_err(Fail::Trim)?;
    if let Some(u) = trim.undecidable() {
        return Err(Fail::Trim(TrimError::Undecidable(u)));
    }
    let s = Surf::of(f.surface()).ok_or(Fail::SurfaceEval)?;
    let reversed = f.sense() == Sense::Reversed;
    let mut notes: Vec<FaceNote> = Vec::new();
    let mut work = 0u64;
    let mut loops = polygons(body, edges, face, s, &trim, &mut notes)?;
    let chart = match turned {
        Some(t) => Chart { s: Surf::A(t), own: Some(s) },
        None => Chart { s, own: None },
    };
    let s = chart.s;
    if turned.is_some() {
        cut::rewrite(s, &mut loops, &edges.points)?;
        notes.push(FaceNote::ChartTurned);
    }
    let mut new_points: Vec<[f64; 3]> = Vec::new();
    let first_new = edges.points.len() as u64;
    let mut cuts = 0;
    let mut polys: Vec<Poly> = if s.periods() == [None, None] {
        loops.into_iter().map(|l| l.0).collect()
    } else {
        cut::turn_at_poles(s, &mut loops, reversed);
        let (lo, hi) = uv_box(loops.iter().flat_map(|l| l.0 .0.iter().map(|b| b.uv)));
        let joints = Joints { s, points: &edges.points, size: [hi[0] - lo[0], hi[1] - lo[1]] };
        for l in loops.iter_mut() {
            cut::join_slits(&joints, &mut l.0, false);
        }
        if cut::is_polygon(&loops, reversed) {
            loops.into_iter().map(|l| l.0).collect()
        } else {
            for l in loops.iter_mut() {
                cut::join_slits(&joints, &mut l.0, true);
            }
            let job = cut::Job { chart, trim: &trim, reversed, first_new, params };
            let mut open = cut::open(job, &loops, &mut work)?;
            // Moved by whole periods, the two sides of a slit may differ by rounding again.
            for p in core::iter::once(&mut open.poly).chain(&mut open.holes) {
                cut::join_slits(&joints, p, false);
            }
            new_points = open.new_points;
            cuts = open.cuts;
            notes.push(FaceNote::CutOpen { cuts });
            let mut polys = vec![open.poly];
            polys.append(&mut open.holes);
            polys
        }
    };
    let (lo, hi) = uv_box(polys.iter().flat_map(|p| p.0.iter().map(|b| b.uv)));
    touch(&Joints { s, points: &edges.points, size: [hi[0] - lo[0], hi[1] - lo[1]] }, &mut polys);
    let [su, sv] = metric_at(s, lo, hi)?;
    let probes = Probes::of(s);
    let grid = seed_grid(s, lo, hi, [su, sv], params, probes.as_ref().filter(|_| spans))?;
    // The apex of a cone: every point of the pole line gets columns, and there are no seeds.
    let apex = matches!(s, Surf::A(AnalyticSurface::Cone(_))) && cut::meets_pole(s, &polys);
    if apex || cuts > 0 {
        for p in polys.iter_mut() {
            cut::divide_pole_lines(s, p, lo[0] * su, (hi[0] - lo[0]) * su, grid.n[0], su);
        }
    }

    // Boundary list, duplicates refused.
    let mut bpts: Vec<BPt> = Vec::new();
    let mut segs: Vec<(usize, usize, bool)> = Vec::new();
    let mut of_poly: Vec<usize> = Vec::new();
    for (j, (poly, kinds)) in polys.iter().enumerate() {
        of_poly.resize(of_poly.len() + poly.len(), j);
        let base = bpts.len();
        let n = poly.len();
        for m in 0..n {
            let kind = kinds.get((m + 1) % n).copied().unwrap_or(false);
            segs.push((base + m, base + (m + 1) % n, kind));
        }
        bpts.extend_from_slice(poly);
    }
    let slits = slits(&bpts, &of_poly, &mut segs, &used_twice(body, edges, face));
    let mut order: Vec<usize> = (0..bpts.len()).filter(|&i| slits.of.get(i) == Some(&i)).collect();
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
    if grid.skipped > 0 {
        notes.push(FaceNote::CurvatureSamplesSkipped { count: grid.skipped });
    }
    let (w, h_box) = (xhi[0] - xlo[0], xhi[1] - xlo[1]);
    let mut report = SeedReport { kappa: grid.kappa, ..SeedReport::default() };
    let mut seeds: Vec<[f64; 2]> = Vec::new();
    if let Some((h, wanted)) = grid.spacing {
        let [nx, ny] = grid.n;
        if h.to_bits() != wanted.to_bits() {
            notes.push(FaceNote::SeedSpacingWidened { wanted_m: wanted, used_m: h });
        }
        if nx >= 2 && ny >= 2 && !apex {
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
            let reg_cap = REG_PER_CELL.saturating_mul(nx).saturating_mul(ny).max(REG_LEAST);
            let mut reg: Vec<(usize, u32)> = Vec::new();
            for (k, &(a, b, _)) in segs.iter().enumerate() {
                let (Some(pa), Some(pb)) = (bx.get(a), bx.get(b)) else {
                    return Err(Fail::Triangulation);
                };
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
        // The second side of a slit is the first one's vertices.
        if slits.of.get(v as usize - 4).is_none_or(|&k| k + 4 == v as usize) {
            cdt.insert(v)?;
        }
    }
    for &(a, b, _) in &segs {
        let (a, b) = (u32::try_from(a + 4), u32::try_from(b + 4));
        let (Ok(a), Ok(b)) = (a, b) else {
            return Err(Fail::Budget { what: "points" });
        };
        cdt.recover(a, b)?;
    }
    let par = cdt.parity(&slits.edges)?;

    // Output.
    let mut kept: Vec<[u32; 3]> = Vec::new();
    let mut dropped: Vec<[u32; 3]> = Vec::new();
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
        let x = if reversed { [x[0], x[2], x[1]] } else { *x };
        if dup {
            dropped.push(x);
        } else {
            kept.push(x);
        }
    }
    if !dropped.is_empty() {
        notes.push(FaceNote::PoleTrianglesDropped { count: dropped.len() });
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
    // The vertices in the chart of the mesh, and where they are: a shared index, or a seed's.
    let mut chart_uv: Vec<[f64; 2]> = Vec::new();
    let mut place: Vec<u64> = Vec::new();
    let mut checks = FaceChecks::default();
    let mut firsts = vec![NONE as u64; new_points.len()];
    let mut twins: Vec<[u64; 2]> = Vec::new();
    for (v, &u) in used.iter().enumerate() {
        if !u {
            continue;
        }
        let vr = if v < first_seed {
            let b = v.checked_sub(4).and_then(|k| bpts.get(k)).ok_or(Fail::Triangulation)?;
            if let Some(q) = b.ix.checked_sub(first_new).and_then(|k| new_points.get(k as usize)) {
                let me = verts.len() as u64;
                match firsts.get_mut((b.ix - first_new) as usize) {
                    Some(f) if *f == NONE as u64 => {
                        *f = me;
                        checks.interior_vertices += 1;
                    }
                    Some(f) => twins.push([*f, me]),
                    None => return Err(Fail::Triangulation),
                }
                if let Some(slot) = number.get_mut(v) {
                    *slot = me;
                }
                xyz.push(*q);
                chart_uv.push(b.uv);
                place.push(b.ix);
                verts.push(VertexRef::Interior { uv: chart.own_uv(b.uv)?, xyz: *q });
                continue;
            }
            let p = *edges.points.get(usize::try_from(b.ix).map_err(|_| Fail::Mismatch)?).ok_or(Fail::Mismatch)?;
            xyz.push(p);
            chart_uv.push(b.uv);
            place.push(b.ix);
            VertexRef::Boundary { index: b.ix, uv: chart.own_uv(b.uv)? }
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
            chart_uv.push(uv);
            place.push(first_new + (new_points.len() + v) as u64);
            VertexRef::Interior { uv: chart.own_uv(uv)?, xyz: p }
        };
        if let Some(slot) = number.get_mut(v) {
            *slot = verts.len() as u64;
        }
        verts.push(vr);
    }
    // Rule 9: what the boundary and the seed spacing leave open.
    let mut chord = asked.chordal_m;
    if let Some((h, _)) = grid.spacing.filter(|(h, wanted)| h > wanted && !apex) {
        chord = larger(chord, ((h * h) * grid.least) / 8.0);
    }
    let mut rim = 0.0;
    for &(a, b, _) in segs.iter().filter(|s| s.2) {
        let at = |i: usize| Some((bpts.get(i)?.uv, *edges.points.get(usize::try_from(bpts.get(i)?.ix).ok()?)?));
        if let (Some((ua, pa)), Some((ub, pb))) = (at(a), at(b)) {
            let d = distance(s, mid(pa, pb), mid(ua, ub));
            rim = if d.is_finite() { larger(rim, d) } else { rim };
        }
    }
    let bow = bow(body, edges, face, s, &bpts, &segs);
    let hull = match s {
        Surf::N(n) => Some(Hull::of(n)),
        Surf::A(_) => None,
    };
    let mut deviation_m = 0.0;
    let mut against = false;
    let sign = if reversed { -1.0 } else { 1.0 };
    let mut tris: Vec<[u64; 3]> = Vec::with_capacity(kept.len());
    let mut edge_list: Vec<(u32, u32)> = Vec::with_capacity(3 * kept.len());
    let mut directed: Vec<(Option<u64>, Option<u64>)> = Vec::with_capacity(3 * kept.len());
    // At a pole every chart point of the vertex is the same end of an edge.
    let poles = s.poles();
    let mut at_pole: BTreeMap<u64, u32> = BTreeMap::new();
    let ends: Vec<u32> = (0..n_pts)
        .map(|v| match (v as usize).checked_sub(4).and_then(|k| bpts.get(k)) {
            Some(b) if cut::at_pole(&poles, b.uv) => *at_pole.entry(b.ix).or_insert(v),
            _ => v,
        })
        .collect();
    let end = |v: u32| ends.get(v as usize).copied().unwrap_or(v);
    for x in &kept {
        cdt.tick(trim.effort().saturating_add(4))?;
        let mut t = [0u64; 3];
        let mut uvs = [[0.0f64; 2]; 3];
        let mut ps = [[0.0f64; 3]; 3];
        for (k, &v) in x.iter().enumerate() {
            let nmb = *number.get(v as usize).ok_or(Fail::Triangulation)?;
            let at = usize::try_from(nmb).map_err(|_| Fail::Triangulation)?;
            t[k] = nmb;
            uvs[k] = *chart_uv.get(at).ok_or(Fail::Triangulation)?;
            ps[k] = *xyz.get(at).ok_or(Fail::Triangulation)?;
        }
        let cu = [(uvs[0][0] + uvs[1][0]) + uvs[2][0], (uvs[0][1] + uvs[1][1]) + uvs[2][1]];
        let c = [cu[0] / 3.0, cu[1] / 3.0];
        let own = chart.own_uv(c)?;
        let class = classify_uv(&trim, own[0], own[1], params.trim_tol_m).map_err(Fail::Trim)?;
        if class != TrimClass::Inside {
            // Beside a rim that bows into the face (rule 8).
            if bow <= params.trim_tol_m {
                return Err(Fail::CentroidNotInside { class });
            }
            cdt.tick(trim.effort())?;
            let near = classify_uv(&trim, own[0], own[1], params.trim_tol_m + bow).map_err(Fail::Trim)?;
            if near != TrimClass::OnBoundary {
                return Err(Fail::CentroidNotInside { class });
            }
        }
        checks.centroids_inside += 1;
        let (_, dsu, dsv) = eval1(s, c)?;
        let nf = cross(dsu, dsv);
        let nf = [sign * nf[0], sign * nf[1], sign * nf[2]];
        let nt = cross(sub3(ps[1], ps[0]), sub3(ps[2], ps[0]));
        let (Some(lf), Some(lt)) = (norm3(nf), norm3(nt)) else {
            return Err(Fail::OrientationMismatch);
        };
        let agree = dot3(nt, nf);
        if agree.is_nan() || agree <= ORIENT_MARGIN * (lt * lf) {
            if hull.is_none() || agree.is_nan() {
                return Err(Fail::OrientationMismatch);
            }
            against = true;
        } else {
            checks.orientations += 1;
        }
        if let Some(hull) = &hull {
            let mut cells = 0;
            deviation_m = hull.bound(uvs, ps, deviation_m, chord / 1024.0, &mut cells).at_most;
            cdt.tick(cells)?;
        } else {
            let centre = core::array::from_fn(|i| ((ps[0][i] + ps[1][i]) + ps[2][i]) / 3.0);
            deviation_m = larger(deviation_m, distance(s, centre, c));
            for k in 0..3 {
                let j = (k + 1) % 3;
                deviation_m = larger(deviation_m, distance(s, mid(ps[k], ps[j]), mid(uvs[k], uvs[j])));
            }
        }
        for k in 0..3 {
            let (a, b) = (end(x[k]), end(x[(k + 1) % 3]));
            edge_list.push(if a < b { (a, b) } else { (b, a) });
            let at = |k: usize| usize::try_from(t[k % 3]).ok().and_then(|i| place.get(i)).copied();
            directed.push((at(k), at(k + 1)));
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
    // Two chords of the chart between the same two points would be one edge of the mesh.
    directed.sort_unstable();
    if directed.windows(2).any(|w| w.first() == w.last()) {
        return Err(Fail::BoundaryNotConforming);
    }
    for &(a, b, kind) in &segs {
        // A cut is checked like an edge, but not counted as one; a pole line has no length.
        let ends = (bpts.get(a).map(|p| p.ix), bpts.get(b).map(|p| p.ix));
        if !kind && (cuts == 0 || ends.0 == ends.1) {
            continue;
        }
        let (a, b) = (a as u32 + 4, b as u32 + 4);
        let both = slits.edges.binary_search(&if a < b { (a, b) } else { (b, a) }).is_ok();
        let (a, b) = (end(a), end(b));
        let e = if a < b { (a, b) } else { (b, a) };
        let lo_ix = edge_list.partition_point(|x| *x < e);
        let hi_ix = edge_list.partition_point(|x| *x <= e);
        if hi_ix - lo_ix != 1 + usize::from(both) {
            return Err(Fail::BoundaryNotConforming);
        }
        checks.boundary_segments += usize::from(kind);
    }
    // A detail between the curvature samples shows here first; the next attempt asks every span.
    let chords = if hull.is_some() && !spans { NEAR_CHORDS } else { FAR_CHORDS };
    let limit_m = chords * chord + 2.0 * rim;
    if deviation_m.is_nan() {
        return Err(Fail::FarFromSurface { deviation_m, limit_m });
    }
    if tris.is_empty() {
        // Only reachable for a face whose every segment merged away: no mesh, with a reason.
        return Err(Fail::Triangulation);
    }
    let numbered = |x: [u32; 3]| -> Option<[u64; 3]> {
        let [a, b, c] = x.map(|v| number.get(v as usize).copied().filter(|n| *n != NONE as u64));
        Some([a?, b?, c?])
    };
    let mesh = FaceMesh {
        face: f.id().clone(),
        face_ix: face,
        verts,
        places: xyz,
        chart: chart_uv,
        turned: turned.copied(),
        same: place,
        tris,
        poles: dropped.into_iter().filter_map(numbered).collect(),
        notes,
        checks,
        seeds: report,
        metric: [su, sv],
        twins,
        deviation_m,
    };
    Ok((mesh, limit_m, against))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use fid_geo_nurbs::{NurbsSurface, NurbsSurfaceParts};

    /// Rule 9 on a NURBS surface: a quarter of a cylinder of radius 2, whose parameter does not run
    /// evenly. From a start that is off, the distance comes out right, and never too small.
    #[test]
    fn distance_from_a_nurbs_surface() {
        let w = core::f64::consts::FRAC_1_SQRT_2;
        let ctrl = [[2.0, 0.0], [2.0, 2.0], [0.0, 2.0]];
        let n = NurbsSurface::new(NurbsSurfaceParts {
            degree_u: 2,
            degree_v: 1,
            knots_u: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            knots_v: vec![0.0, 0.0, 1.0, 1.0],
            n_u: 3,
            n_v: 2,
            ctrl: ctrl.iter().flat_map(|&[x, y]| [[x, y, 0.0], [x, y, 5.0]]).collect(),
            weights: Some(vec![1.0, 1.0, w, w, 1.0, 1.0]),
            periodic_u: false,
            periodic_v: false,
        })
        .unwrap();
        for (i, off) in [0.0, 1e-6, -1e-3, 0.3, -1.0].into_iter().enumerate() {
            for k in 1..8 {
                let (s, c) = (f64::from(k) * 0.19).sin_cos();
                let q = [(2.0 + off) * c, (2.0 + off) * s, 0.5 + i as f64];
                let u = f64::from(k) * 0.19 / core::f64::consts::FRAC_PI_2;
                let d = distance(Surf::N(&n), q, [u + 0.05, 0.3]);
                assert!(d >= abs(off) - 1e-15 && d <= abs(off) * 1.001 + 1e-9, "{off} {k}: {d:e}");
            }
        }
    }
}
