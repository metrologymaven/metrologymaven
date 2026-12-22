//! B-rep defect detection without repair. Spec node `GEO.CAD.TOPO.VALID`.
//!
//! [`validate`] checks a built [`Body`] against the conditions the rest of GEO relies on and
//! returns a [`ValidationReport`] listing every [`Defect`] with its entity IDs and measured
//! value, and every check it could not make as an [`Unchecked`] item. It takes the body by
//! shared reference and never changes it (REQ-006): there is no repair, healing or rebuild.
//!
//! **Fail closed.** A validator never reports a body clean when it could not check it: a
//! body is valid only when [`ValidationReport::is_valid`] holds (no defects, none truncated,
//! nothing unchecked). A value that cannot be computed because a curve or pcurve is broken is
//! reported as an infinite gap or deviation; a check that cannot be made for another reason
//! is an [`Unchecked`] item `{ check, entity, reason }`.
//!
//! # What a built body already guarantees
//!
//! [`BodyBuilder::build`](super::model::BodyBuilder::build) (spec node GEO.CAD.TOPO.MODEL)
//! refuses a description whose loops do not close through shared vertices, an edge with
//! more than two coedges, two coedges of one edge with the same sense, and an edge used once
//! in a shell declared closed. So on a [`Body`] the combinatorial kinds can only arise in the
//! forms below; [`Defect::NonManifoldEdge`] and a [`Defect::DanglingEdge`] with no use cannot
//! arise at all and are kept so the report type covers REQ-GEO.CAD.TOPO-004 in full.
//!
//! # The checks (one tolerance `tol_m` in metres for every gap and deviation)
//!
//! - **OpenLoop** (REQ-001). For each loop, each coedge `k` and the next one `k + 1`
//!   (cyclically): the end point of coedge `k` is its edge curve at `t1` (`t0` for a
//!   `Reversed` coedge), the start point of coedge `k + 1` its edge curve at `t0` (`t1`); an
//!   edge without a curve uses its vertex. `gap_m` is the largest 3-D distance
//!   `hypot(hypot(e0, e1), e2)` over the loop's junctions (infinite at a junction whose curve
//!   cannot be evaluated or whose distance overflows); the loop is reported once when
//!   `gap_m > tol_m`.
//! - **SelfIntersectingLoop** (REQ-002). The trimming polylines of a face are those of
//!   [`TrimIndex`] (GEO.CAD.TOPO.TRIM, built from the pcurves [`derive_pcurves`] gives at
//!   `tol_m`), with exact chart points `x + k P`. Segments are swept in the order
//!   (least rounded `u`, segment index); two segments whose (margin-widened) boxes overlap are
//!   tested with the exact orientation predicates of [`exact`]. Two segments that follow each
//!   other in a loop and share their joining point only meet there unless they are collinear
//!   and fold back; any other common point is an intersection, except at a corner (below). Every loop that takes part in
//!   an intersection (with itself or with another loop of the face) is reported once. A face
//!   whose boundary TRIM cannot assemble cannot be swept: it is unchecked (entity the face,
//!   reason the [`Undecidable`] code), except when TRIM's reason is a failed pcurve or a
//!   doubly periodic winding, which are reported as PcurveFailed and SeamWinding defects.
//!   *Corners.* A derived pcurve is only known to `tol_m`, so where two edges share a vertex
//!   their pcurves miss it by different rounding errors: they stop short of each other or
//!   cross, and the connector between them can run back over either. That is no property of
//!   the body, and turning the body changes it. So a common point of two segments of one loop
//!   does not count when the piece of boundary it cuts off (between the two segments, their
//!   ends up to the common point included) lies within `tol_m` of the vertex in space. It is
//!   decided without computing the common point: each segment is cut back to the tolerance
//!   and the exact predicates are asked again. A crossing that cuts off anything longer, a
//!   retraced side made of two edges, and any contact of two loops are still reported.
//!   *Slits.* An edge that a loop runs out and back along (a sphere's seam through a pole, a
//!   cut into a face) touches itself all along: contacts of its two uses do not count, and
//!   where such an edge ends, neither does a contact of two segments that reach coedge ends joined
//!   there (the loop goes from one to the other, or they are the same end of a slit, step by
//!   step) and, cut back to the tolerance, no longer touch. Another edge that passes there, or a
//!   second visit of the loop to the vertex, is still reported.
//! - **DanglingEdge** (REQ-003). A body is *declared solid* when at least one of its shells is
//!   declared closed. In a solid body an edge with fewer than two coedges is dangling; `uses`
//!   is its coedge count. (Such an edge lies in an open shell of the body: the builder refuses
//!   it in a closed one.)
//! - **NonManifoldEdge** (REQ-003). In a solid body an edge used by more than two distinct
//!   faces; `uses` is the face count.
//! - **InconsistentOrientation** (REQ-004). TRIM's convention is that the material of a face
//!   lies left of each loop in the `(u, v)` chart for a `Same` face and right of it for a
//!   `Reversed` face. Each loop's signed area (shoelace over the rounded segment ends, relative
//!   to the loop's first vertex) gives its turning sense. Relative to the face sense the outer
//!   loop (the one marked outer, else the only loop, else the loop of strictly largest area)
//!   must turn counter-clockwise and every inner loop clockwise: then the face *agrees* with
//!   its sense; all of them the other way round, it *disagrees*. Anything else leaves the
//!   face undetermined, with the reason `NoLoops`, `NoBoundary` (TRIM could not assemble it),
//!   `LoopWinds` (a loop winds a period, as on a band or hemisphere), `AreaUndecided`
//!   (`|area| <= 2^-40 sum |terms|` or not finite), `OuterUnknown` or `LoopsDisagree`. The
//!   builder already makes the two coedges of a closed-shell edge opposite in sense, so they
//!   traverse the edge in the same direction relative to their face senses exactly when one of
//!   their two faces agrees and the other disagrees: such an edge (two coedges in two faces of
//!   a closed shell) is reported. When either face is undetermined the edge is unchecked
//!   (entity the edge, reason the lesser code of its undetermined faces); an undetermined face
//!   never counts as agreeing.
//! - **EdgeOffSurface** (REQ-005). For every edge with a curve and every distinct face of its
//!   coedges, the curve at the 33 parameters `t0 + ((t1 - t0) k) / 32` (`t_32 = t1`) is
//!   inverted onto the face surface: an analytic surface by its closed form (the distance is
//!   used whether or not the foot is unique), a NURBS surface by GEO.NURBS.INVERT (a certified
//!   answer, tied or not; an uncertified one gives its best known distance, an upper bound).
//!   A sample needs no inversion where a trimming curve of the edge on that surface already
//!   leads to a point within `tol_m` of it.
//!   `deviation_m` is the largest distance; infinite when the curve cannot be evaluated at a
//!   sample. A sample whose distance cannot be measured makes the edge unchecked
//!   (`SurfaceInversion`), as do an edge without a curve (`NoEdgeCurve`) and a face without a
//!   surface the evaluators know (`NoSurface`); the entity is the edge.
//! - **PcurveMismatch** (REQ-005). For every coedge with an imported pcurve,
//!   [`pcurve_disagreement`] (33 parameters); reported above `tol_m`. A pcurve, curve or
//!   surface that cannot be evaluated gives an infinite deviation; a coedge whose edge has no
//!   3-D curve is unchecked (`NoEdgeCurve`).
//! - **PcurveFailed**, passed through from [`derive_pcurves`] at `tol_m`: the coedge, the
//!   [`FailReason`] and the best deviation measured (infinite when none was).
//! - **SeamWinding**, passed through from [`derive_pcurves`] for a winding loop on a surface
//!   periodic in both directions (a torus or a doubly periodic NURBS) when the windings of the
//!   face's loops do not add up to zero, so that they bound nothing, and for a loop that winds
//!   more than one period in either direction. On a surface
//!   periodic in one direction a loop winding once is a valid band or cap
//!   (GEO.CAD.TOPO.PCURVE REQ-004) and is not a defect.
//!
//! # Order and cap (REQ-007)
//!
//! Defects are sorted by kind in the order of [`DefectKind`], then by ascending
//! [`TopologyId`] of the primary entity (the face second for EdgeOffSurface). With a cap the
//! first `cap` defects are kept and `truncated` counts the rest. Unchecked items are sorted by
//! check (the same kind order), entity ID and reason, without duplicates, and are never
//! capped.
//!
//! # Determinism (D0, KNP-1)
//!
//! Binary64 `+ - * /` one operation at a time (no FMA, no `f64::min`/`max`), `hypot` from
//! `fid_num`, trigonometry only inside GEO.NURBS, exact integer predicates for every
//! intersection decision, vectors and B-trees only, fixed iteration orders. Nothing panics.
//!
//! [`exact`]: super::trim::exact

use core::cmp::Ordering;
use core::fmt;
use std::collections::{BTreeMap, BTreeSet};

use fid_geo_nurbs::InvertError;

use super::geom::CurveDef;
use super::model::{Body, CoedgeIx, EdgeIx, FaceIx, LoopIx, Sense, TopologyId};
use super::pcurve::{
    curve_point, derive_pcurves, dist3, grid, larger, pcurve_disagreement, DisagreementError, FailReason, Inverter,
    PcurveError, Pcurves, Surf, TrimCurve,
};
use super::trim::exact::{cmp, orient, Shifted};
use super::trim::{TrimIndex, TrimSeg, Undecidable};

/// Default validation tolerance in metres [unverified: needs evidence from IO.CORP STEP
/// corpora].
pub const DEFAULT_VALID_TOL_M: f64 = 1e-7;

/// Edge parameters sampled for [`Defect::EdgeOffSurface`] (REQ-005).
pub const EDGE_SAMPLES: usize = 33;

/// `2^-40`: relative margin on rounded chart boxes and the area threshold.
const REL: f64 = 1.0 / 1_099_511_627_776.0;

/// The kind of a defect; the declaration order is the report order (REQ-007).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DefectKind {
    OpenLoop,
    SelfIntersectingLoop,
    DanglingEdge,
    NonManifoldEdge,
    InconsistentOrientation,
    EdgeOffSurface,
    PcurveMismatch,
    PcurveFailed,
    SeamWinding,
}

impl DefectKind {
    /// Stable variant name.
    pub fn code(self) -> &'static str {
        match self {
            DefectKind::OpenLoop => "OpenLoop",
            DefectKind::SelfIntersectingLoop => "SelfIntersectingLoop",
            DefectKind::DanglingEdge => "DanglingEdge",
            DefectKind::NonManifoldEdge => "NonManifoldEdge",
            DefectKind::InconsistentOrientation => "InconsistentOrientation",
            DefectKind::EdgeOffSurface => "EdgeOffSurface",
            DefectKind::PcurveMismatch => "PcurveMismatch",
            DefectKind::PcurveFailed => "PcurveFailed",
            DefectKind::SeamWinding => "SeamWinding",
        }
    }
}

/// One defect, with the stable IDs of its entities and its measured value.
#[derive(Debug, Clone, PartialEq)]
pub enum Defect {
    /// REQ-001: the largest 3-D gap between consecutive coedges of the loop.
    OpenLoop { r#loop: TopologyId, gap_m: f64 },
    /// REQ-002: the loop's trimming polyline meets itself or another loop of its face.
    SelfIntersectingLoop { r#loop: TopologyId },
    /// REQ-003: an edge of a solid body with `uses` (< 2) coedges.
    DanglingEdge { edge: TopologyId, uses: u64 },
    /// REQ-003: an edge of a solid body used by `uses` (> 2) faces.
    NonManifoldEdge { edge: TopologyId, uses: u64 },
    /// REQ-004: the edge's two coedges traverse it in the same direction relative to their
    /// face senses.
    InconsistentOrientation { edge: TopologyId },
    /// REQ-005: the edge curve is `deviation_m` from the face surface at its worst sample.
    EdgeOffSurface { edge: TopologyId, face: TopologyId, deviation_m: f64 },
    /// REQ-005: the imported pcurve's surface image is `deviation_m` from the edge curve.
    PcurveMismatch { coedge: TopologyId, deviation_m: f64 },
    /// GEO.CAD.TOPO.PCURVE REQ-003: no trimming curve for the coedge.
    PcurveFailed { coedge: TopologyId, reason: FailReason, best_deviation_m: f64 },
    /// GEO.CAD.TOPO.PCURVE REQ-004: a winding loop that cannot bound its face (module docs).
    SeamWinding { r#loop: TopologyId, periods: [i64; 2] },
}

impl Defect {
    /// The kind of this defect.
    pub fn kind(&self) -> DefectKind {
        match self {
            Defect::OpenLoop { .. } => DefectKind::OpenLoop,
            Defect::SelfIntersectingLoop { .. } => DefectKind::SelfIntersectingLoop,
            Defect::DanglingEdge { .. } => DefectKind::DanglingEdge,
            Defect::NonManifoldEdge { .. } => DefectKind::NonManifoldEdge,
            Defect::InconsistentOrientation { .. } => DefectKind::InconsistentOrientation,
            Defect::EdgeOffSurface { .. } => DefectKind::EdgeOffSurface,
            Defect::PcurveMismatch { .. } => DefectKind::PcurveMismatch,
            Defect::PcurveFailed { .. } => DefectKind::PcurveFailed,
            Defect::SeamWinding { .. } => DefectKind::SeamWinding,
        }
    }

    /// The primary entity: the loop, edge or coedge the defect is about.
    pub fn entity(&self) -> &TopologyId {
        match self {
            Defect::OpenLoop { r#loop, .. }
            | Defect::SelfIntersectingLoop { r#loop }
            | Defect::SeamWinding { r#loop, .. } => r#loop,
            Defect::DanglingEdge { edge, .. }
            | Defect::NonManifoldEdge { edge, .. }
            | Defect::InconsistentOrientation { edge }
            | Defect::EdgeOffSurface { edge, .. } => edge,
            Defect::PcurveMismatch { coedge, .. } | Defect::PcurveFailed { coedge, .. } => coedge,
        }
    }

    /// The second entity, if any (the face of an EdgeOffSurface).
    pub fn second(&self) -> Option<&TopologyId> {
        match self {
            Defect::EdgeOffSurface { face, .. } => Some(face),
            _ => None,
        }
    }

    /// REQ-007 order: kind, then primary ID, then second ID.
    fn order(&self, o: &Defect) -> Ordering {
        self.kind()
            .cmp(&o.kind())
            .then_with(|| self.entity().cmp(o.entity()))
            .then_with(|| self.second().cmp(&o.second()))
    }
}

/// A check that could not be made on one entity, so the body is not reported clean
/// (a validator never reports a body clean when it could not check it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unchecked {
    /// The check that could not be made.
    pub check: DefectKind,
    /// The entity it could not be made on (see the module documentation per check).
    pub entity: TopologyId,
    /// Why, as a stable code.
    pub reason: &'static str,
}

impl Unchecked {
    /// REQ-007 order: check, then entity ID, then reason.
    fn order(&self, o: &Unchecked) -> Ordering {
        self.check.cmp(&o.check).then_with(|| self.entity.cmp(&o.entity)).then_with(|| self.reason.cmp(o.reason))
    }
}

/// The result of [`validate`].
#[derive(Debug, Clone, PartialEq)]
pub struct ValidationReport {
    /// The tolerance the body was checked with, metres.
    pub tolerance_m: f64,
    /// The defects in REQ-007 order, at most `cap` of them.
    pub defects: Vec<Defect>,
    /// Defects found beyond the cap.
    pub truncated: u64,
    /// Every check that could not be made, in REQ-007 order; never capped.
    pub unchecked: Vec<Unchecked>,
}

impl ValidationReport {
    /// The body is valid only when nothing was found and nothing was left unchecked.
    pub fn is_valid(&self) -> bool {
        self.defects.is_empty() && self.truncated == 0 && self.unchecked.is_empty()
    }
}

/// Defects and unchecked items while the checks run.
#[derive(Default)]
struct Acc {
    defects: Vec<Defect>,
    unchecked: Vec<Unchecked>,
}

impl Acc {
    fn defect(&mut self, d: Defect) {
        self.defects.push(d);
    }

    fn skip(&mut self, check: DefectKind, entity: Option<TopologyId>, reason: &'static str) {
        if let Some(entity) = entity {
            self.unchecked.push(Unchecked { check, entity, reason });
        }
    }
}

/// Why [`validate`] produced no report. Defects are data, never errors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ValidError {
    /// `tol_m` is not a finite positive number.
    BadTolerance { value: f64 },
    /// PCURVE or TRIM refused the body in a way a built body cannot cause (fail closed).
    Internal { code: &'static str },
    /// The caller stopped [`validate_until`].
    Cancelled,
}

impl ValidError {
    /// Stable variant name.
    pub fn code(&self) -> &'static str {
        match self {
            ValidError::BadTolerance { .. } => "BadTolerance",
            ValidError::Internal { .. } => "Internal",
            ValidError::Cancelled => "Cancelled",
        }
    }
}

impl fmt::Display for ValidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ValidError::BadTolerance { value } => write!(f, "tolerance {value} is not finite and positive"),
            ValidError::Internal { code } => write!(f, "validation could not run: {code}"),
            ValidError::Cancelled => f.write_str("validation was cancelled"),
        }
    }
}

impl core::error::Error for ValidError {}

/// Checks `body` with tolerance `tol_m` metres and returns every defect in REQ-007 order, at
/// most `cap` of them (see the module documentation). The body is only read.
pub fn validate(body: &Body, tol_m: f64, cap: Option<u64>) -> Result<ValidationReport, ValidError> {
    validate_until(body, tol_m, cap, &|| false)
}

/// Asked between two steps of the work: whether to stop.
type Stop<'a> = &'a dyn Fn() -> bool;

fn go_on(stop: Stop<'_>) -> Result<(), ValidError> {
    if stop() {
        Err(ValidError::Cancelled)
    } else {
        Ok(())
    }
}

/// [`validate`], given up with [`ValidError::Cancelled`] once `stop` says so. It is asked before
/// the trimming curves are derived, then before each face and each edge on a face.
pub fn validate_until(
    body: &Body,
    tol_m: f64,
    cap: Option<u64>,
    stop: &dyn Fn() -> bool,
) -> Result<ValidationReport, ValidError> {
    if !(tol_m.is_finite() && tol_m > 0.0) {
        return Err(ValidError::BadTolerance { value: tol_m });
    }
    go_on(stop)?;
    let pcurves = derive_pcurves(body, tol_m).map_err(|e| match e {
        PcurveError::BadTolerance { value } => ValidError::BadTolerance { value },
        other => ValidError::Internal { code: other.code() },
    })?;
    let mut indexes = Vec::with_capacity(body.faces().len());
    for i in 0..body.faces().len() {
        go_on(stop)?;
        let ix =
            TrimIndex::build(body, &pcurves, FaceIx::at(i)).map_err(|e| ValidError::Internal { code: e.code() })?;
        indexes.push(ix);
    }
    let mut acc = Acc::default();
    open_loops(body, tol_m, &mut acc);
    self_intersections(body, &indexes, tol_m, stop, &mut acc)?;
    edge_uses(body, &mut acc);
    orientation(body, &indexes, &mut acc);
    off_surface(body, &pcurves, tol_m, stop, &mut acc)?;
    mismatches(body, tol_m, &mut acc);
    pcurve_reports(body, &pcurves, &indexes, &mut acc);
    let Acc { mut defects, mut unchecked } = acc;
    defects.sort_by(|a, b| a.order(b));
    unchecked.sort_by(|a, b| a.order(b));
    unchecked.dedup();
    let mut truncated = 0u64;
    if let Some(c) = cap {
        let keep = usize::try_from(c).unwrap_or(usize::MAX);
        if defects.len() > keep {
            truncated = u64::try_from(defects.len() - keep).unwrap_or(u64::MAX);
            defects.truncate(keep);
        }
    }
    Ok(ValidationReport { tolerance_m: tol_m, defects, truncated, unchecked })
}

// ---------------------------------------------------------------- ids

fn loop_id(body: &Body, l: LoopIx) -> Option<TopologyId> {
    body.r#loop(l).map(|x| x.id().clone())
}

fn edge_id(body: &Body, e: EdgeIx) -> Option<TopologyId> {
    body.edge(e).map(|x| x.id().clone())
}

fn coedge_id(body: &Body, c: CoedgeIx) -> Option<TopologyId> {
    body.coedge(c).map(|x| x.id().clone())
}

fn face_id(body: &Body, f: FaceIx) -> Option<TopologyId> {
    body.face(f).map(|x| x.id().clone())
}

// ---------------------------------------------------------------- REQ-001 open loops

/// The start (`end == false`) or end point of a coedge; `None` when its edge curve cannot be
/// evaluated there (a broken curve).
fn coedge_point(body: &Body, c: CoedgeIx, end: bool) -> Option<[f64; 3]> {
    let ce = body.coedge(c)?;
    let e = body.edge(ce.edge())?;
    let [t0, t1] = e.param_range();
    let at_t1 = end == (ce.sense() == Sense::Same);
    match e.curve() {
        Some(curve) => curve_point(curve, if at_t1 { t1 } else { t0 }).ok(),
        None => body.vertex(if at_t1 { e.end() } else { e.start() }).map(|v| v.point()),
    }
}

fn open_loops(body: &Body, tol: f64, acc: &mut Acc) {
    for (li, lp) in body.loops().iter().enumerate() {
        let cs = lp.coedges();
        let n = cs.len();
        let mut worst = 0.0;
        for k in 0..n {
            let (Some(&a), Some(&b)) = (cs.get(k), cs.get((k + 1) % n)) else { continue };
            // A junction that cannot be evaluated or measured is an unbounded gap.
            let d = match (coedge_point(body, a, true), coedge_point(body, b, false)) {
                (Some(p), Some(q)) => dist3(p, q).unwrap_or(f64::INFINITY),
                _ => f64::INFINITY,
            };
            worst = larger(worst, d);
        }
        if worst > tol {
            if let Some(id) = loop_id(body, LoopIx::at(li)) {
                acc.defect(Defect::OpenLoop { r#loop: id, gap_m: worst });
            }
        }
    }
}

// ---------------------------------------------------------------- REQ-002 self-intersection

type P2 = [Shifted; 2];

struct Seg {
    a: P2,
    b: P2,
    lo: [f64; 2],
    hi: [f64; 2],
    margin: f64,
    loop_pos: usize,
    coedge: CoedgeIx,
}

fn exact_point(x: [f64; 2], k: [i64; 2], periods: [Option<f64>; 2]) -> P2 {
    core::array::from_fn(|i| Shifted { x: x[i], k: k[i], p: periods[i].unwrap_or(0.0) })
}

fn same_point(p: &P2, q: &P2) -> bool {
    cmp(p[0], q[0]) == Some(Ordering::Equal) && cmp(p[1], q[1]) == Some(Ordering::Equal)
}

fn abs(x: f64) -> f64 {
    if x < 0.0 {
        0.0 - x
    } else {
        x
    }
}

fn seg_of(g: &TrimSeg, periods: [Option<f64>; 2]) -> Seg {
    let [lo, hi] = g.bbox;
    let margin = REL * ((1.0 + (abs(lo[0]) + abs(lo[1]))) + (abs(hi[0]) + abs(hi[1])));
    Seg {
        a: exact_point(g.pa.x, g.pa.k, periods),
        b: exact_point(g.pb.x, g.pb.k, periods),
        lo,
        hi,
        margin,
        loop_pos: g.loop_ix,
        coedge: g.coedge_ix,
    }
}

/// `p` lies within the closed box of `a` and `b` (exactly); `p` is collinear with them.
fn within(a: &P2, b: &P2, p: &P2) -> bool {
    (0..2).all(|i| {
        let (ca, cb) = (cmp(p[i], a[i]), cmp(p[i], b[i]));
        !matches!(
            (ca, cb),
            (Some(Ordering::Greater), Some(Ordering::Greater)) | (Some(Ordering::Less), Some(Ordering::Less))
        ) && ca.is_some()
            && cb.is_some()
    })
}

/// Whether the closed segments `a b` and `c d` share a point (exact).
fn segments_meet(a: &P2, b: &P2, c: &P2, d: &P2) -> bool {
    let (Some(o1), Some(o2), Some(o3), Some(o4)) =
        (orient(*a, *b, *c), orient(*a, *b, *d), orient(*c, *d, *a), orient(*c, *d, *b))
    else {
        return false;
    };
    let opposite = |x: Ordering, y: Ordering| x != Ordering::Equal && y != Ordering::Equal && x != y;
    if opposite(o1, o2) && opposite(o3, o4) {
        return true;
    }
    (o1 == Ordering::Equal && within(a, b, c))
        || (o2 == Ordering::Equal && within(a, b, d))
        || (o3 == Ordering::Equal && within(c, d, a))
        || (o4 == Ordering::Equal && within(c, d, b))
}

/// `a -> b` followed by `b -> d`: they meet beyond `b` only when collinear and folding back.
fn folds_back(a: &P2, b: &P2, d: &P2) -> bool {
    if orient(*a, *b, *d) != Some(Ordering::Equal) {
        return false;
    }
    for ((&ai, &bi), &di) in a.iter().zip(b).zip(d) {
        let ab = cmp(ai, bi);
        if ab != Some(Ordering::Equal) {
            return ab.is_some() && cmp(di, bi) == ab;
        }
    }
    false
}

/// Steps per segment when its extent in space is sampled.
const EXTENT_STEPS: usize = 8;

/// Halvings when a segment is cut back to the tolerance (from a chart length to an ulp of it).
const CUT_HALVINGS: usize = 64;

/// Lengths in space on a face's surface, against the tolerance.
struct Metric<'a> {
    surf: Surf<'a>,
    tol: f64,
}

fn rounded(p: &P2) -> [f64; 2] {
    p.map(|c| c.x + c.k as f64 * c.p)
}

impl Metric<'_> {
    /// Whether the chart segment `a b` stays within the tolerance of `centre` (at its ends and
    /// the steps between them).
    fn close(&self, centre: [f64; 3], a: &P2, b: &P2) -> bool {
        let (a, b) = (rounded(a), rounded(b));
        (0..=EXTENT_STEPS).all(|k| {
            let uv = core::array::from_fn(|i| grid(a[i], b[i], k, EXTENT_STEPS));
            self.surf.point(uv).ok().and_then(|q| dist3(q, centre)).is_some_and(|d| d <= self.tol)
        })
    }

    /// The segment from `far` to `near` without its end next to `near`: a point within the
    /// tolerance of `centre`, and no nearer to it than half of what the tolerance allows.
    /// `None` when all of the segment is that close.
    fn cut(&self, centre: [f64; 3], far: &P2, near: &P2) -> Option<P2> {
        if self.close(centre, far, near) {
            return None;
        }
        let (f, n) = (rounded(far), rounded(near));
        let mut s = 1.0;
        for _ in 0..CUT_HALVINGS {
            s *= 0.5;
            let m = core::array::from_fn(|i| Shifted { x: near[i].x + (f[i] - n[i]) * s, ..near[i] });
            if self.close(centre, &m, near) {
                return Some(m);
            }
        }
        Some(*near)
    }

    /// Whether segments `i` and `j` of one loop meet only in cutting off the boundary between
    /// them, from the end of `i` to the start of `j`, and all of that, meeting point included,
    /// is within the tolerance: a corner (module docs, REQ-002).
    fn corner(&self, segs: &[Seg], next: &[usize], i: usize, j: usize) -> bool {
        let (Some(g), Some(h)) = (segs.get(i), segs.get(j)) else { return false };
        if g.loop_pos != h.loop_pos {
            return false;
        }
        let Ok(centre) = self.surf.point(rounded(&g.b)) else { return false };
        let mut at = next.get(i).copied();
        for _ in 0..segs.len() {
            match at.and_then(|k| segs.get(k).map(|s| (k, s))) {
                Some((k, _)) if k == j => break,
                Some((k, s)) if self.close(centre, &s.a, &s.b) => at = next.get(k).copied(),
                _ => return false,
            }
        }
        if at != Some(j) || !self.close(centre, &h.a, &h.a) {
            return false;
        }
        // What is left of each segment beyond the corner must not meet the other one.
        let beyond_i = self.cut(centre, &g.a, &g.b).is_some_and(|m| segments_meet(&g.a, &m, &h.a, &h.b));
        let beyond_j = self.cut(centre, &h.b, &h.a).is_some_and(|m| segments_meet(&g.a, &g.b, &m, &h.b));
        !(beyond_i || beyond_j)
    }

    /// Whether segments `i` and `j` reach the given ends of their coedges, which lie at `vertex`,
    /// and meet nowhere farther from it than the tolerance.
    fn only_at(&self, vertex: [f64; 3], segs: &[Seg], i: (usize, bool), j: (usize, bool)) -> bool {
        let (Some(g), Some(h)) = (segs.get(i.0), segs.get(j.0)) else { return false };
        // The part of a segment beyond the vertex, or no such end.
        let beyond = |(k, end): (usize, bool), s: &Seg| {
            let (far, near) = if end { (&s.a, &s.b) } else { (&s.b, &s.a) };
            let rest: &mut dyn Iterator<Item = &Seg> =
                if end { &mut segs.iter().skip(k + 1) } else { &mut segs.iter().take(k).rev() };
            let reaches = self.close(vertex, near, near)
                && rest.take_while(|t| t.coedge == s.coedge).all(|t| self.close(vertex, &t.a, &t.b));
            reaches.then(|| self.cut(vertex, far, near).map(|m| (*far, m)))
        };
        let (Some(x), Some(y)) = (beyond(i, g), beyond(j, h)) else { return false };
        !(x.is_some_and(|(p, q)| segments_meet(&p, &q, &h.a, &h.b))
            || y.is_some_and(|(p, q)| segments_meet(&g.a, &g.b, &p, &q)))
    }
}

/// The edges that a loop of the face uses twice, and what joins at their ends.
#[derive(Default)]
struct Slits {
    /// The two coedges, smaller first.
    uses: BTreeSet<(CoedgeIx, CoedgeIx)>,
    /// The coedge ends (`true`: the end) that join at an end of such an edge, by the joint: the
    /// loop goes from one to the next, or both are the same end of a slit.
    ends: BTreeMap<(CoedgeIx, bool), usize>,
    /// Where each joint lies.
    at: Vec<[f64; 3]>,
}

impl Slits {
    fn of(body: &Body, loops: &[LoopIx]) -> Slits {
        let mut out = Slits::default();
        for l in loops {
            let cs = body.r#loop(*l).map_or(&[][..], |l| l.coedges());
            // The other use of the edge at each position.
            let mut twin: Vec<Option<usize>> = vec![None; cs.len()];
            let mut first: BTreeMap<EdgeIx, usize> = BTreeMap::new();
            for (k, &c) in cs.iter().enumerate() {
                let Some(e) = body.coedge(c).map(|c| c.edge()) else { continue };
                let Some(o) = first.insert(e, k) else { continue };
                if let (Some(&d), Some(x)) = (cs.get(o), twin.get_mut(o)) {
                    *x = Some(k);
                    out.uses.insert(if d < c { (d, c) } else { (c, d) });
                }
                if let Some(x) = twin.get_mut(k) {
                    *x = Some(o);
                }
            }
            let sense = |k: usize| cs.get(k).and_then(|&c| body.coedge(c)).map(|c| c.sense());
            for (k, &c) in cs.iter().enumerate() {
                if twin.get(k).copied().flatten().is_none() {
                    continue;
                }
                for end in [false, true] {
                    if out.ends.contains_key(&(c, end)) {
                        continue;
                    }
                    let Some(at) = coedge_point(body, c, end) else { continue };
                    // Everything that hangs together here.
                    let mut todo = vec![(k, end)];
                    while let Some((k, end)) = todo.pop() {
                        let Some(&c) = cs.get(k) else { continue };
                        if out.ends.insert((c, end), out.at.len()).is_some() {
                            continue;
                        }
                        let n = cs.len();
                        todo.push(if end { ((k + 1) % n, false) } else { ((k + n - 1) % n, true) });
                        if let Some(t) = twin.get(k).copied().flatten() {
                            todo.push((t, end == (sense(t) == sense(k))));
                        }
                    }
                    out.at.push(at);
                }
            }
        }
        out
    }

    /// Whether a contact of segments `i` and `j` is a slit's own (module docs).
    fn allow(&self, m: &Metric<'_>, segs: &[Seg], i: usize, j: usize) -> bool {
        let (Some(g), Some(h)) = (segs.get(i), segs.get(j)) else { return false };
        let pair = if g.coedge < h.coedge { (g.coedge, h.coedge) } else { (h.coedge, g.coedge) };
        let ends = |c: CoedgeIx| [false, true].map(|end| self.ends.get(&(c, end)).map(|&at| (at, end)));
        self.uses.contains(&pair)
            || ends(g.coedge).iter().flatten().any(|&(at, x)| {
                ends(h.coedge)
                    .iter()
                    .flatten()
                    .any(|&(b, y)| at == b && self.at.get(at).is_some_and(|&p| m.only_at(p, segs, (i, x), (j, y))))
            })
    }
}

/// Loop positions of the face that take part in an intersection.
fn face_intersections(ix: &TrimIndex, metric: Option<&Metric<'_>>, slits: &Slits) -> BTreeSet<usize> {
    let chart = ix.chart();
    let periods = [chart.period_u, chart.period_v];
    let segs: Vec<Seg> = ix.segments().iter().map(|g| seg_of(g, periods)).collect();
    let n = segs.len();
    // Cyclic successor of each segment within its loop (segments are stored loop by loop).
    let mut next = vec![0usize; n];
    let mut start = 0usize;
    while start < n {
        let lp = segs.get(start).map_or(0, |s| s.loop_pos);
        let mut end = start;
        while end < n && segs.get(end).is_some_and(|s| s.loop_pos == lp) {
            end += 1;
        }
        for k in start..end {
            if let Some(slot) = next.get_mut(k) {
                *slot = if k + 1 < end { k + 1 } else { start };
            }
        }
        start = end;
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&i, &j| {
        let (li, lj) = (segs.get(i).map_or(0.0, |s| s.lo[0]), segs.get(j).map_or(0.0, |s| s.lo[0]));
        li.total_cmp(&lj).then(i.cmp(&j))
    });
    let max_margin = segs.iter().fold(0.0, |m, s| larger(m, s.margin));
    let mut hit = BTreeSet::new();
    let mut active: Vec<usize> = Vec::new();
    for &j in &order {
        let Some(s) = segs.get(j) else { continue };
        active.retain(|&i| segs.get(i).is_some_and(|a| a.hi[0] + (a.margin + max_margin) >= s.lo[0]));
        for &i in &active {
            let Some(g) = segs.get(i) else { continue };
            let m = g.margin + s.margin;
            if g.lo[1] > s.hi[1] + m || s.lo[1] > g.hi[1] + m || g.lo[0] > s.hi[0] + m || s.lo[0] > g.hi[0] + m {
                continue;
            }
            let meet = if i == j {
                false
            } else if next.get(i) == Some(&j) && same_point(&g.b, &s.a) {
                folds_back(&g.a, &g.b, &s.b)
            } else if next.get(j) == Some(&i) && same_point(&s.b, &g.a) {
                folds_back(&s.a, &s.b, &g.b)
            } else {
                segments_meet(&g.a, &g.b, &s.a, &s.b)
            };
            let corner = |m: &Metric<'_>| m.corner(&segs, &next, i, j) || m.corner(&segs, &next, j, i);
            if meet && !metric.is_some_and(|m| corner(m) || slits.allow(m, &segs, i, j)) {
                hit.insert(g.loop_pos);
                hit.insert(s.loop_pos);
            }
        }
        active.push(j);
    }
    hit
}

fn self_intersections(
    body: &Body,
    indexes: &[TrimIndex],
    tol: f64,
    stop: Stop<'_>,
    acc: &mut Acc,
) -> Result<(), ValidError> {
    for (fi, ix) in indexes.iter().enumerate() {
        go_on(stop)?;
        let Some(face) = body.face(FaceIx::at(fi)) else { continue };
        if let Some(u) = ix.undecidable() {
            // A failed pcurve and a doubly periodic winding are reported as defects already.
            if !matches!(u, Undecidable::PcurveFailed { .. } | Undecidable::Winding { .. }) {
                acc.skip(DefectKind::SelfIntersectingLoop, Some(face.id().clone()), u.code());
            }
            continue;
        }
        let metric = Surf::of(face.surface()).map(|surf| Metric { surf, tol });
        for pos in face_intersections(ix, metric.as_ref(), &Slits::of(body, face.loops())) {
            if let Some(id) = face.loops().get(pos).and_then(|&l| loop_id(body, l)) {
                acc.defect(Defect::SelfIntersectingLoop { r#loop: id });
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- REQ-003 edge uses

/// Coedges of every edge, canonical order.
fn edge_coedges(body: &Body) -> Vec<Vec<CoedgeIx>> {
    let mut uses = vec![Vec::new(); body.edges().len()];
    for ci in 0..body.coedges().len() {
        let c = CoedgeIx::at(ci);
        if let Some(u) = body.coedge(c).and_then(|ce| uses.get_mut(ce.edge().index())) {
            u.push(c);
        }
    }
    uses
}

fn face_of(body: &Body, c: CoedgeIx) -> Option<FaceIx> {
    body.r#loop(body.coedge(c)?.r#loop()).map(|l| l.face())
}

fn edge_uses(body: &Body, acc: &mut Acc) {
    let solid = body.shells().iter().any(|s| s.closed());
    if !solid {
        return;
    }
    for (ei, cs) in edge_coedges(body).iter().enumerate() {
        let Some(id) = edge_id(body, EdgeIx::at(ei)) else { continue };
        let faces: BTreeSet<FaceIx> = cs.iter().filter_map(|&c| face_of(body, c)).collect();
        if cs.len() < 2 {
            acc.defect(Defect::DanglingEdge { edge: id, uses: cs.len() as u64 });
        } else if faces.len() > 2 {
            acc.defect(Defect::NonManifoldEdge { edge: id, uses: faces.len() as u64 });
        }
    }
}

// ---------------------------------------------------------------- REQ-004 orientation

/// Whether the face's loops disagree with its sense (`Ok(true)`), agree (`Ok(false)`), or why
/// that cannot be told (see the module documentation).
fn flipped(body: &Body, fi: usize, ix: &TrimIndex) -> Result<bool, &'static str> {
    let face = body.face(FaceIx::at(fi)).ok_or("NoFace")?;
    if face.loops().is_empty() {
        return Err("NoLoops");
    }
    if ix.undecidable().is_some() {
        return Err("NoBoundary");
    }
    if !(0..face.loops().len()).all(|j| ix.turns(j) == [0, 0]) {
        return Err("LoopWinds");
    }
    // Signed area per loop, each relative to its first vertex.
    let n = face.loops().len();
    let mut area = vec![0.0f64; n];
    let mut mag = vec![0.0f64; n];
    let mut reference: Option<(usize, [f64; 2])> = None;
    for g in ix.segments() {
        let r = match reference {
            Some((pos, r)) if pos == g.loop_ix => r,
            _ => {
                reference = Some((g.loop_ix, g.a));
                g.a
            }
        };
        let (ax, ay, bx, by) = (g.a[0] - r[0], g.a[1] - r[1], g.b[0] - r[0], g.b[1] - r[1]);
        let left = ax * by;
        let right = ay * bx;
        if let (Some(a), Some(m)) = (area.get_mut(g.loop_ix), mag.get_mut(g.loop_ix)) {
            *a += left - right;
            *m += abs(left) + abs(right);
        }
    }
    let mut sign = Vec::with_capacity(n);
    for (a, m) in area.iter().zip(&mag) {
        if !(a.is_finite() && m.is_finite()) || abs(*a) <= REL * *m {
            return Err("AreaUndecided");
        }
        sign.push(*a > 0.0);
    }
    // The outer loop: the one marked outer, else the only loop, else the largest by area.
    let marked: Vec<usize> = face
        .loops()
        .iter()
        .enumerate()
        .filter(|(_, &l)| body.r#loop(l).is_some_and(|x| x.outer()))
        .map(|(i, _)| i)
        .collect();
    let outer = match marked.as_slice() {
        [o] => *o,
        [] if n == 1 => 0,
        [] => {
            let mut best: Option<(usize, f64)> = None;
            let mut tie = false;
            for (i, a) in area.iter().enumerate() {
                let v = abs(*a);
                match best {
                    Some((_, b)) if v == b => tie = true,
                    Some((_, b)) if v < b => {}
                    _ => {
                        best = Some((i, v));
                        tie = false;
                    }
                }
            }
            match best {
                Some((i, _)) if !tie => i,
                _ => return Err("OuterUnknown"),
            }
        }
        _ => return Err("OuterUnknown"),
    };
    // Relative to the face sense: the outer loop counter-clockwise, every inner loop clockwise.
    let same = face.sense() == Sense::Same;
    let ccw = |i: usize| sign.get(i).is_some_and(|&p| p == same);
    let outer_ccw = ccw(outer);
    if (0..n).filter(|&i| i != outer).all(|i| ccw(i) != outer_ccw) {
        Ok(!outer_ccw)
    } else {
        Err("LoopsDisagree")
    }
}

fn orientation(body: &Body, indexes: &[TrimIndex], acc: &mut Acc) {
    let flips: Vec<Result<bool, &'static str>> =
        indexes.iter().enumerate().map(|(fi, ix)| flipped(body, fi, ix)).collect();
    for (ei, cs) in edge_coedges(body).iter().enumerate() {
        let [a, b] = cs.as_slice() else { continue };
        let (Some(fa), Some(fb)) = (face_of(body, *a), face_of(body, *b)) else { continue };
        if fa == fb {
            continue;
        }
        let closed = body.face(fa).and_then(|f| body.shell(f.shell())).is_some_and(|s| s.closed());
        if !closed {
            continue;
        }
        let id = edge_id(body, EdgeIx::at(ei));
        let xa = flips.get(fa.index()).copied().unwrap_or(Err("NoFace"));
        let xb = flips.get(fb.index()).copied().unwrap_or(Err("NoFace"));
        match (xa, xb) {
            (Ok(x), Ok(y)) => {
                if x != y {
                    if let Some(id) = id {
                        acc.defect(Defect::InconsistentOrientation { edge: id });
                    }
                }
            }
            // Never "agrees": the edge is unchecked, with the lesser reason code.
            (Err(r), Ok(_)) | (Ok(_), Err(r)) => acc.skip(DefectKind::InconsistentOrientation, id, r),
            (Err(r), Err(q)) => acc.skip(DefectKind::InconsistentOrientation, id, if q < r { q } else { r }),
        }
    }
}

// ---------------------------------------------------------------- REQ-005 deviations

/// Distance from `q` to the surface, or `None` when it cannot be measured.
fn surface_distance(on: &Inverter<'_>, q: [f64; 3]) -> Option<f64> {
    let d = match on {
        Inverter::A(a) => a.invert(q).ok()?.distance,
        Inverter::N(n) => match n.invert(q) {
            Ok(i) => i.distance,
            Err(InvertError::NonConvergence { best }) => best.distance,
            Err(_) => return None,
        },
    };
    d.is_finite().then_some(d)
}

/// The largest distance of the 33 samples, and whether all could be measured (no inversion
/// fault). A curve that cannot be evaluated is infinitely far. Where one of the trimming curves
/// `known` of the edge on the surface leads to a point within `tol` of the curve, the surface is no
/// farther than that and is not searched for the closest point.
fn curve_deviation(on: &Inverter<'_>, c: &CurveDef, range: [f64; 2], known: &[&TrimCurve], tol: f64) -> (f64, bool) {
    let mut worst = 0.0;
    let mut measured_all = true;
    for k in 0..EDGE_SAMPLES {
        let t = grid(range[0], range[1], k, EDGE_SAMPLES - 1);
        let Ok(q) = curve_point(c, t) else { return (f64::INFINITY, measured_all) };
        let beside = |p: &&TrimCurve| p.at(t).and_then(|uv| on.surf().point(uv).ok()).and_then(|x| dist3(x, q));
        if let Some(d) = known.iter().filter_map(beside).find(|&d| d <= tol) {
            worst = larger(worst, d);
            continue;
        }
        match surface_distance(on, q) {
            Some(d) => worst = larger(worst, d),
            None => measured_all = false,
        }
    }
    (worst, measured_all)
}

fn off_surface(body: &Body, pcurves: &Pcurves, tol: f64, stop: Stop<'_>, acc: &mut Acc) -> Result<(), ValidError> {
    let mut inverters: BTreeMap<FaceIx, Inverter<'_>> = BTreeMap::new();
    for (ei, cs) in edge_coedges(body).iter().enumerate() {
        let Some(edge) = body.edge(EdgeIx::at(ei)) else { continue };
        let eid = Some(edge.id().clone());
        let Some(curve) = edge.curve() else {
            acc.skip(DefectKind::EdgeOffSurface, eid, "NoEdgeCurve");
            continue;
        };
        let faces: BTreeSet<FaceIx> = cs.iter().filter_map(|&c| face_of(body, c)).collect();
        for f in faces {
            go_on(stop)?;
            let Some(s) = body.face(f).and_then(|x| Surf::of(x.surface())) else {
                acc.skip(DefectKind::EdgeOffSurface, eid.clone(), "NoSurface");
                continue;
            };
            let known: Vec<&TrimCurve> = cs
                .iter()
                .filter(|&&c| face_of(body, c) == Some(f))
                .filter_map(|c| pcurves.curves.get(c.index())?.as_ref().ok())
                .collect();
            let on = inverters.entry(f).or_insert_with(|| Inverter::of(s));
            let (dev, measured_all) = curve_deviation(on, curve, edge.param_range(), &known, tol);
            if !measured_all {
                acc.skip(DefectKind::EdgeOffSurface, eid.clone(), "SurfaceInversion");
            }
            if dev > tol {
                if let (Some(e), Some(fid)) = (eid.clone(), face_id(body, f)) {
                    acc.defect(Defect::EdgeOffSurface { edge: e, face: fid, deviation_m: dev });
                }
            }
        }
    }
    Ok(())
}

fn mismatches(body: &Body, tol: f64, acc: &mut Acc) {
    for (ci, ce) in body.coedges().iter().enumerate() {
        if ce.pcurve().is_none() {
            continue;
        }
        let c = CoedgeIx::at(ci);
        let id = coedge_id(body, c);
        let d = match pcurve_disagreement(body, c) {
            Ok(d) => d,
            // Nothing in 3-D to compare the pcurve with.
            Err(DisagreementError::NoEdgeCurve) => {
                acc.skip(DefectKind::PcurveMismatch, id, "NoEdgeCurve");
                continue;
            }
            // A pcurve, curve or surface that cannot be evaluated disagrees without bound.
            Err(_) => f64::INFINITY,
        };
        if d > tol {
            if let Some(id) = id {
                acc.defect(Defect::PcurveMismatch { coedge: id, deviation_m: d });
            }
        }
    }
}

// ---------------------------------------------------------------- PCURVE pass-through

fn pcurve_reports(body: &Body, pcurves: &Pcurves, indexes: &[TrimIndex], acc: &mut Acc) {
    for r in &pcurves.curves {
        if let Err(PcurveError::PcurveFailed { coedge, best_deviation_m, reason }) = r {
            if let Some(id) = coedge_id(body, *coedge) {
                acc.defect(Defect::PcurveFailed { coedge: id, reason: *reason, best_deviation_m: *best_deviation_m });
            }
        }
    }
    for w in &pcurves.windings {
        let PcurveError::SeamWinding { r#loop, periods } = w else { continue };
        let Some(face) = body.r#loop(*r#loop).map(|l| l.face()) else { continue };
        let doubly = pcurves.charts.get(face.index()).is_some_and(|c| c.period_u.is_some() && c.period_v.is_some());
        let twice = |x: &[i64; 2]| x.iter().any(|p| p.unsigned_abs() > 1);
        // TRIM knows which way a half turn at a pole goes; a pcurve's rounding may have it otherwise.
        let own = indexes.get(face.index()).filter(|ix| !doubly && ix.undecidable().is_none());
        let place = || body.face(face)?.loops().iter().position(|l| l == r#loop);
        let more_than_once = twice(periods) && own.zip(place()).is_none_or(|(ix, j)| twice(&ix.turns(j)));
        // The other loops of the face have a report of their own when they wind.
        let mut total = [0i64; 2];
        for x in &pcurves.windings {
            if let PcurveError::SeamWinding { r#loop: l, periods } = x {
                if body.r#loop(*l).map(|l| l.face()) == Some(face) {
                    total = [total[0] + periods[0], total[1] + periods[1]];
                }
            }
        }
        if (doubly && total != [0, 0]) || more_than_once {
            if let Some(id) = loop_id(body, *r#loop) {
                acc.defect(Defect::SeamWinding { r#loop: id, periods: *periods });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn p(x: f64, y: f64) -> P2 {
        [Shifted::plain(x), Shifted::plain(y)]
    }

    /// REQ-005: a trimming curve that leads close enough to the edge settles a sample, and its own
    /// distance is what counts; one that does not leaves it to the closest point.
    #[test]
    fn a_trimming_curve_spares_the_search() {
        use crate::topo::geom::{CurveParams, Frame, SurfaceDef, SurfaceParams};
        let frame = Frame { origin: [0.0; 3], axis: [0.0, 0.0, 1.0], ref_dir: [1.0, 0.0, 0.0] };
        let plane = SurfaceDef::analytic(SurfaceParams::Plane { frame }).unwrap();
        let line = CurveDef::analytic(CurveParams::Line { frame }).unwrap();
        let s = Surf::of(&plane).unwrap();
        let beside = |v: f64| TrimCurve::Derived { uv: vec![[1.0, v], [0.0, v]], t: vec![1.0, 0.0], max_dev_m: v };
        let (near, far) = (beside(0.75), beside(1.25));
        let deviation = |known: &[&TrimCurve]| curve_deviation(&Inverter::of(s), &line, [0.0, 1.0], known, 1.0);
        assert_eq!(deviation(&[]), (0.0, true));
        assert_eq!(deviation(&[&far]), (0.0, true));
        assert_eq!(deviation(&[&near]), (0.75, true));
        assert_eq!(deviation(&[&far, &near]), (0.75, true));
        // Outside of its parameters a trimming curve says nothing.
        assert_eq!(near.at(1.5), None);
        assert_eq!(near.at(0.25), Some([0.25, 0.75]));
    }

    #[test]
    fn segment_predicates() {
        // Proper crossing, touching at an end, collinear overlap, disjoint collinear.
        assert!(segments_meet(&p(0.0, 0.0), &p(1.0, 1.0), &p(1.0, 0.0), &p(0.0, 1.0)));
        assert!(segments_meet(&p(0.0, 0.0), &p(1.0, 0.0), &p(0.5, 0.0), &p(0.5, 1.0)));
        assert!(segments_meet(&p(0.0, 0.0), &p(2.0, 0.0), &p(1.0, 0.0), &p(3.0, 0.0)));
        assert!(!segments_meet(&p(0.0, 0.0), &p(1.0, 0.0), &p(2.0, 0.0), &p(3.0, 0.0)));
        assert!(!segments_meet(&p(0.0, 0.0), &p(1.0, 0.0), &p(0.0, 1.0), &p(1.0, 1.0)));
        // A shared joint: straight on, a turn, and a fold back.
        assert!(!folds_back(&p(0.0, 0.0), &p(1.0, 0.0), &p(2.0, 0.0)));
        assert!(!folds_back(&p(0.0, 0.0), &p(1.0, 0.0), &p(1.0, 1.0)));
        assert!(folds_back(&p(0.0, 0.0), &p(1.0, 0.0), &p(0.5, 0.0)));
        assert!(!folds_back(&p(0.0, 0.0), &p(0.0, 1.0), &p(0.0, 2.0)));
        assert!(folds_back(&p(0.0, 0.0), &p(0.0, 1.0), &p(0.0, -1.0)));
        assert!(folds_back(&p(0.0, 0.0), &p(0.0, 1.0), &p(0.0, 0.25)));
    }

    #[test]
    fn shifted_points_compare_by_value() {
        let tau = core::f64::consts::TAU;
        let a = [Shifted { x: tau, k: 0, p: tau }, Shifted::plain(0.0)];
        let b = [Shifted { x: 0.0, k: 1, p: tau }, Shifted::plain(0.0)];
        assert!(same_point(&a, &b));
        assert!(!same_point(&a, &p(0.0, 0.0)));
    }

    #[test]
    fn kind_order_is_the_declaration_order() {
        let kinds = [
            DefectKind::OpenLoop,
            DefectKind::SelfIntersectingLoop,
            DefectKind::DanglingEdge,
            DefectKind::NonManifoldEdge,
            DefectKind::InconsistentOrientation,
            DefectKind::EdgeOffSurface,
            DefectKind::PcurveMismatch,
            DefectKind::PcurveFailed,
            DefectKind::SeamWinding,
        ];
        assert!(kinds.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(kinds.map(DefectKind::code)[8], "SeamWinding");
    }
}
