//! Shared edge discretisation. Spec node `GEO.CAD.TESS.EDGE`.
//!
//! [`tessellate_edges`] samples every edge of a checked [`Body`] exactly once, under a chordal
//! tolerance `t` and an angular tolerance `a` ([`EdgeTessParams`]), gives each body vertex and
//! each interior edge sample one shared mesh vertex index, and maps the samples into the face
//! chart of every coedge, so the two faces that meet at an edge are later meshed against the
//! same boundary points (REQ-002). [`sample_curve`] is the per-edge step on its own.
//!
//! # Pinned rules (value-affecting; `fixtures/geo/cad/tess/make_tess_fixtures.py` checks them
//! against an independent 60-digit closed-form oracle)
//!
//! **Points.** `P(s)` is the edge curve at `s` and `T(s)` its first derivative, both from the
//! GEO.NURBS evaluators. A NURBS evaluator that clamps `s` to its domain is an error
//! ([`SampleError::CurveEval`]), never a silent move.
//!
//! **Segment check.** A segment `(L, R)` with parameters `tl < tr` has the midpoint
//! `tm = (tl + tr) * 0.5` and the quarter points `tq1 = (tl + tm) * 0.5`,
//! `tq3 = (tm + tr) * 0.5` (the midpoints of its two halves). Its chordal error is the largest
//! distance from `P(tq1)`, `P(tm)`, `P(tq3)` to the chord *segment* `[P(tl), P(tr)]` (to the
//! point `P(tl)` when the chord has zero length, as for the first segment of a closed edge).
//! Its angular error is the largest of the angles between `T(tl)` and `T(tr)`, and between
//! `T(s)` and each of `T(tl)`, `T(tr)` for `s` in `tq1`, `tm`, `tq3`. The angle between two
//! tangents is `atan2(|A x B|, A . B)` (fid-num's KNP-1 `atan2`) after each tangent is scaled
//! by its largest absolute component; a tangent whose components are all zero (a degenerate
//! point) or that is not finite makes the angle infinite. The segment passes when its
//! chordal error is at most `t` and its angular error at most `a` (REQ-001).
//! For a line and a circle these points are enough: the middle of an arc is farthest from its chord, and the
//! tangent turns evenly. On an ellipse that holds for a part that turns by no more than a right angle
//! ([`ELLIPSE_TURN`]), and no segment of one turns by more.
//!
//! **Splines.** Three points can all lie on the chord while the curve swings between them. So a NURBS curve is
//! looked at in every knot span that the segment meets: the control points of the Bezier piece there
//! (`super::span`) hold it in their hull. The distance to a chord is convex, so no point of the piece is
//! farther than the farthest of them; and every tangent is a sum with positive factors of the steps from one
//! control point to the next, so none is farther from `T(tl)` or `T(tr)` than the farthest step, up to a right angle.
//! Both are bounds and not samples. A piece whose bounds are not within [`NEAR`] of what one of its ends reaches,
//! nor small against the tolerances ([`FINE`]), is halved up to [`LOOKS`] times. Steps
//! below the rounding of the coordinates have no direction and do not count.
//!
//! The angular bound holds up to a right angle and is infinite above.
//!
//! **Corners and stops.** A spline can have a corner at a knot that is repeated as often as its degree, and at one where
//! equal control points leave no derivative. It can also stand still for whole knot spans, where all
//! control points are one point up to rounding. The edge starts with a sample at each corner and one,
//! not two, for each stop; the segment before ends with the tangent from before, and the one after begins with the
//! tangent from after. At a stop at an end of the edge the sample is that end.
//!
//! **Bisection.** The edge starts as the single segment `(t0, t1)` at depth 0, or with one between each two
//! corners. Segments are
//! taken left to right from a stack. A segment that passes, or that is at depth `max_depth`
//! ([`MAX_DEPTH`] = 24 by default), or whose midpoint does not lie strictly between its ends
//! in binary64, is kept: its right parameter is appended to the sample list (which starts with
//! `t0`). Any other segment is replaced by its halves `(L, tm)` and `(tm, R)` at depth + 1, the
//! left half first (REQ-004). A kept segment that does not pass makes the edge out of
//! tolerance: [`EdgeReport::EdgeTolerance`] carries the largest chordal and angular errors of
//! all kept segments, and the samples are kept, so both faces still share them (REQ-005).
//!
//! **Vertex indices.** Edges are processed in ascending [`TopologyId`] order. Walking each
//! edge's samples in order, an end sample takes the index of its body vertex (a new index the
//! first time that vertex is met) and every interior sample a new index, so one body vertex
//! is one mesh vertex and the indices depend only on the IDs, never on the canonical order
//! (REQ-002, REQ-004). The mesh point of a body vertex is its stored point; the point of an
//! interior sample is `P(s)`, on the curve by construction. The distance between `P(t0)`,
//! `P(t1)` and the stored end vertices is checked against [`ON_CURVE_TOL_M`] = 1e-12 m and
//! reported as [`EdgeReport::VertexOffCurve`] when larger (REQ-003).
//!
//! Where two loops of a face touch at a point, a hole that just reaches the foot of a rib, a file can
//! have a vertex for each. Vertices of different loops of one face within [`TOUCH_TOL_M`] of each other
//! are therefore one mesh vertex, at the stored point of the one with the lowest ID.
//!
//! **Surface gap.** For each distinct face of an edge's coedges (ascending face order) every
//! mesh point of the edge is projected onto the face surface: an analytic surface by its
//! closed form (the distance counts whether or not the foot is unique), a NURBS surface by
//! GEO.NURBS.INVERT. A certified answer is a measured distance; an uncertified one is its best
//! known distance, an upper bound, and sets `gap_upper_bound`. `max_surface_gap_m` is the
//! largest distance, or `None` when any distance could not be obtained (then
//! [`EdgeReport::GapUnmeasured`] names the face): a partial maximum is never reported as the
//! maximum (REQ-003).
//!
//! **Coedge uv.** A coedge walks its edge's samples in its own direction (reversed for a
//! `Reversed` coedge), and its `vertex_ix` is the edge's list in that order. Its uv points come
//! from its GEO.CAD.TOPO.PCURVE trim curve plus the chart offset of its loop: an imported pcurve
//! is evaluated at the sample parameter (same-parameter convention; a clamping NURBS pcurve is
//! [`UvError::PcurveEval`]); a derived polyline is interpolated linearly in `t`, an exact
//! parameter hit taking the first polyline vertex at that parameter. A seam edge has two
//! coedges in one face with their own trim curves, so its one sample list appears at both
//! sides of the chart. A coedge without a trim curve keeps its `vertex_ix`; only its uv is an
//! error.
//!
//! # Determinism (D0, KNP-1)
//!
//! Binary64 `+ - * /` written out one operation at a time (no fused multiply-add, comparisons
//! instead of the float minimum and maximum functions), `hypot` and `atan2` from `fid_num::f`,
//! curve and surface evaluation and inversion only inside GEO.NURBS. Fixed order everywhere,
//! a stack bounded by the depth limit, vectors only, every loop bounded by
//! [`EdgeTessParams::max_samples`]. Nothing panics.

use core::fmt;

use std::collections::BTreeMap;

use fid_geo_nurbs::{AnalyticCurve, Curve, EvalError, InvertError, NurbsCurve, Status, MAX_DEGREE};

use super::span::{restrict, Axis};

use crate::topo::geom::{Curve2, CurveDef};
use crate::topo::model::{Body, CoedgeIx, EdgeIx, FaceIx, Sense, TopologyId, VertexIx};
use crate::topo::pcurve::{
    dist3, hypot, larger, pcurve_point, Inverter, PcurveError, Pcurves, Surf, TrimCurve, DEFAULT_TOL_M,
};

/// REQ-004: bisection depth limit below the whole edge range.
pub const MAX_DEPTH: u32 = 24;
/// Default bound on the mesh vertices of one call (all edges together): 2^22.
pub const DEFAULT_MAX_SAMPLES: usize = 4_194_304;
/// Most that the tangent of an ellipse turns in one segment, radians.
pub const ELLIPSE_TURN: f64 = core::f64::consts::FRAC_PI_2;
/// A bound on a piece of a spline is near enough at this many times what the piece reaches.
const NEAR: f64 = 1.0625;
/// So is one below this part of the tolerance.
const FINE: f64 = 0.125;
/// How often a piece of a spline is halved at most for a nearer bound.
const LOOKS: u32 = 5;
/// A turn at a knot by more than this is a corner, radians.
const KINK: f64 = 1e-6;
/// The rounding of a coordinate, as a part of the largest one.
const ROUNDING: f64 = 1.0 / 35_184_372_088_832.0; // 2^-45
/// Vertices of two loops of a face that are no farther apart than this touch, metres: the band in which
/// GEO.CAD.TOPO.TRIM calls a point on the boundary, so what would lie between them is no face.
pub const TOUCH_TOL_M: f64 = DEFAULT_TOL_M;
/// REQ-003: an end vertex farther than this from its edge curve is reported, metres.
pub const ON_CURVE_TOL_M: f64 = 1e-12;

// ---------------------------------------------------------------- public types

/// Tolerances and limits (`EdgeTessParams` of the spec, plus the resource bound).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeTessParams {
    /// Chordal tolerance `t`, metres; finite and positive.
    pub chordal_m: f64,
    /// Angular tolerance `a`, radians; finite, positive and at most pi.
    pub angular_rad: f64,
    /// Bisection depth limit, at most [`MAX_DEPTH`].
    pub max_depth: u32,
    /// Most mesh vertices in one call, at least 2; exceeding it is
    /// [`SampleError::TooManySamples`] (fail closed, nothing is returned).
    pub max_samples: usize,
}

impl EdgeTessParams {
    /// Checked parameters with depth limit [`MAX_DEPTH`] and [`DEFAULT_MAX_SAMPLES`].
    pub fn new(chordal_m: f64, angular_rad: f64) -> Result<EdgeTessParams, SampleError> {
        let p = EdgeTessParams { chordal_m, angular_rad, max_depth: MAX_DEPTH, max_samples: DEFAULT_MAX_SAMPLES };
        p.check()?;
        Ok(p)
    }

    /// Every field in range (the fields are public, so every entry point calls this).
    pub fn check(&self) -> Result<(), SampleError> {
        if !(self.chordal_m.is_finite() && self.chordal_m > 0.0) {
            return Err(SampleError::BadParams { what: "chordal_m" });
        }
        if !(self.angular_rad.is_finite() && self.angular_rad > 0.0 && self.angular_rad <= core::f64::consts::PI) {
            return Err(SampleError::BadParams { what: "angular_rad" });
        }
        if self.max_depth > MAX_DEPTH {
            return Err(SampleError::BadParams { what: "max_depth" });
        }
        if self.max_samples < 2 {
            return Err(SampleError::BadParams { what: "max_samples" });
        }
        Ok(())
    }
}

/// Why [`sample_curve`] (or the whole of [`tessellate_edges`]) has no result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SampleError {
    /// A parameter is out of range (the field name).
    BadParams { what: &'static str },
    /// The range is not finite with `t0 < t1`.
    BadRange,
    /// The curve could not be evaluated at `t` (or was clamped, or a distance overflowed).
    CurveEval { t: f64 },
    /// More than `limit` samples would be produced.
    TooManySamples { limit: usize },
}

impl SampleError {
    /// Stable variant name.
    pub fn code(&self) -> &'static str {
        match self {
            SampleError::BadParams { .. } => "BadParams",
            SampleError::BadRange => "BadRange",
            SampleError::CurveEval { .. } => "CurveEval",
            SampleError::TooManySamples { .. } => "TooManySamples",
        }
    }
}

impl fmt::Display for SampleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SampleError::BadParams { what } => write!(f, "edge tessellation parameter {what} is out of range"),
            SampleError::BadRange => f.write_str("edge parameter range is not finite and increasing"),
            SampleError::CurveEval { t } => write!(f, "edge curve cannot be evaluated at t = {t:e}"),
            SampleError::TooManySamples { limit } => write!(f, "more than {limit} edge samples"),
        }
    }
}

impl core::error::Error for SampleError {}

/// Samples of one curve range ([`sample_curve`]).
#[derive(Debug, Clone, PartialEq)]
pub struct CurveSamples {
    /// Parameters, strictly increasing, from `t0` to `t1`.
    pub t: Vec<f64>,
    /// `P(t)` for every parameter.
    pub points: Vec<[f64; 3]>,
    /// Every kept segment passed both tolerances.
    pub within_tolerance: bool,
    /// Largest chordal error of the kept segments, metres: of a spline a bound, up to rounding.
    pub achieved_m: f64,
    /// Largest angular error of the kept segments, radians (infinite at a degenerate tangent).
    pub achieved_rad: f64,
    /// The chordal error of each kept segment, metres.
    pub segment_m: Vec<f64>,
}

/// The samples of one edge (`EdgeSamples` of the spec, with its gap report).
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeSamples {
    pub edge: EdgeIx,
    /// Edge parameters, strictly increasing (just `[t0, t1]` for an edge whose curve is
    /// missing or cannot be evaluated; see [`EdgeTess::reports`]).
    pub t: Vec<f64>,
    /// Mesh vertex index of every sample; [`EdgeTess::points`] holds the points.
    pub vertex_ix: Vec<u64>,
    /// Largest chordal error of the kept segments, metres, with the distance of the vertices from the curve where
    /// that is reported (infinite when not sampled).
    pub achieved_m: f64,
    /// Largest angular error of the kept segments, radians (infinite when not sampled).
    pub achieved_rad: f64,
    /// The chordal error of each segment, metres, without the distance of the vertices.
    pub segment_m: Vec<f64>,
    /// The distance of the vertices from the curve, metres; zero below [`ON_CURVE_TOL_M`].
    pub vertex_gap_m: f64,
    /// REQ-003: largest distance from a mesh point of the edge to an adjacent face surface;
    /// `None` when any distance could not be obtained.
    pub max_surface_gap_m: Option<f64>,
    /// Some distance in the gap is an uncertified NURBS inversion's upper bound.
    pub gap_upper_bound: bool,
}

/// Why a coedge has no uv points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UvError {
    /// GEO.CAD.TOPO.PCURVE gave this coedge no trim curve.
    Pcurve(PcurveError),
    /// The imported pcurve could not be evaluated at `t` (or clamped it).
    PcurveEval { t: f64 },
    /// `t` lies outside the derived polyline's parameters.
    OutsideTrim { t: f64 },
    /// An interpolated or offset uv is not finite.
    NonFinite { t: f64 },
}

impl UvError {
    /// Stable variant name.
    pub fn code(&self) -> &'static str {
        match self {
            UvError::Pcurve(_) => "Pcurve",
            UvError::PcurveEval { .. } => "PcurveEval",
            UvError::OutsideTrim { .. } => "OutsideTrim",
            UvError::NonFinite { .. } => "NonFinite",
        }
    }
}

/// The edge samples seen from one coedge (`CoedgeUv` of the spec, with its vertex indices).
#[derive(Debug, Clone, PartialEq)]
pub struct CoedgeUv {
    pub coedge: CoedgeIx,
    /// The edge's `vertex_ix` in the coedge's direction (reversed for `Reversed`).
    pub vertex_ix: Vec<u64>,
    /// The samples in the face's unwrapped chart, in the same order.
    pub uv: Result<Vec<[f64; 2]>, UvError>,
}

/// Non-fatal findings, in ascending edge-ID order (per edge: sampling, then vertices, then
/// gaps by ascending face).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EdgeReport {
    /// REQ-005: the tolerances were not met within the depth limit; samples kept.
    EdgeTolerance { edge: EdgeIx, achieved_m: f64, achieved_rad: f64 },
    /// The edge has no 3-D curve: only its end vertices are used.
    NoEdgeCurve { edge: EdgeIx },
    /// The edge curve could not be evaluated: only its end vertices are used.
    CurveEval { edge: EdgeIx, t: f64 },
    /// REQ-003: an end vertex is farther than [`ON_CURVE_TOL_M`] from `P(t0)` or `P(t1)`
    /// (infinite when the distance overflowed).
    VertexOffCurve { edge: EdgeIx, gap_m: f64 },
    /// A distance to this face's surface could not be obtained.
    GapUnmeasured { edge: EdgeIx, face: FaceIx },
}

impl EdgeReport {
    /// Stable variant name.
    pub fn code(&self) -> &'static str {
        match self {
            EdgeReport::EdgeTolerance { .. } => "EdgeTolerance",
            EdgeReport::NoEdgeCurve { .. } => "NoEdgeCurve",
            EdgeReport::CurveEval { .. } => "CurveEval",
            EdgeReport::VertexOffCurve { .. } => "VertexOffCurve",
            EdgeReport::GapUnmeasured { .. } => "GapUnmeasured",
        }
    }

    /// The edge reported.
    pub fn edge(&self) -> EdgeIx {
        match *self {
            EdgeReport::EdgeTolerance { edge, .. }
            | EdgeReport::NoEdgeCurve { edge }
            | EdgeReport::CurveEval { edge, .. }
            | EdgeReport::VertexOffCurve { edge, .. }
            | EdgeReport::GapUnmeasured { edge, .. } => edge,
        }
    }
}

/// Why [`tessellate_edges`] has no result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EdgeTessError {
    /// The parameters are out of range, or the vertex bound was exceeded.
    Sample(SampleError),
    /// The [`Pcurves`] do not belong to this body (coedge, face or loop counts differ).
    PcurvesMismatch,
}

impl EdgeTessError {
    /// Stable variant name.
    pub fn code(&self) -> &'static str {
        match self {
            EdgeTessError::Sample(e) => e.code(),
            EdgeTessError::PcurvesMismatch => "PcurvesMismatch",
        }
    }
}

impl fmt::Display for EdgeTessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EdgeTessError::Sample(e) => e.fmt(f),
            EdgeTessError::PcurvesMismatch => f.write_str("the pcurves do not belong to this body"),
        }
    }
}

impl core::error::Error for EdgeTessError {}

impl From<SampleError> for EdgeTessError {
    fn from(e: SampleError) -> Self {
        EdgeTessError::Sample(e)
    }
}

/// Result of [`tessellate_edges`].
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeTess {
    /// Per edge, in canonical edge order.
    pub edges: Vec<EdgeSamples>,
    /// Per coedge, in canonical coedge order.
    pub coedges: Vec<CoedgeUv>,
    /// Mesh point of every vertex index.
    pub points: Vec<[f64; 3]>,
    /// Non-fatal findings (see [`EdgeReport`]).
    pub reports: Vec<EdgeReport>,
}

// ---------------------------------------------------------------- small geometry

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn abs(x: f64) -> f64 {
    if x < 0.0 {
        -x
    } else {
        x
    }
}

/// The tangent divided by its largest absolute component; `None` when degenerate.
fn scaled(d: [f64; 3]) -> Option<[f64; 3]> {
    if !(d[0].is_finite() && d[1].is_finite() && d[2].is_finite()) {
        return None;
    }
    let m = larger(larger(abs(d[0]), abs(d[1])), abs(d[2]));
    if m > 0.0 {
        Some([d[0] / m, d[1] / m, d[2] / m])
    } else {
        None
    }
}

/// Angle between two tangents (module docs); infinite when either is degenerate.
pub(super) fn angle(a: [f64; 3], b: [f64; 3]) -> f64 {
    let (Some(a), Some(b)) = (scaled(a), scaled(b)) else {
        return f64::INFINITY;
    };
    let c = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let n = match hypot(c[0], c[1]).and_then(|h| hypot(h, c[2])) {
        Some(n) => n,
        None => return f64::INFINITY,
    };
    match fid_num::f::atan2(n, dot(a, b)) {
        Ok(x) if x.is_finite() => x,
        _ => f64::INFINITY,
    }
}

/// Distance from `p` to the segment `[a, b]` (to `a` when the segment has zero length).
fn seg_dist(p: [f64; 3], a: [f64; 3], b: [f64; 3]) -> Option<f64> {
    let e = sub(b, a);
    let ee = dot(e, e);
    if !ee.is_finite() {
        return None;
    }
    if ee == 0.0 {
        return dist3(p, a);
    }
    let s = dot(sub(p, a), e) / ee;
    // Comparisons, not `clamp`: a NaN `s` passes through and fails `dist3` (fail closed).
    #[allow(clippy::manual_clamp)]
    let s = if s < 0.0 {
        0.0
    } else if s > 1.0 {
        1.0
    } else {
        s
    };
    let foot = [a[0] + s * e[0], a[1] + s * e[1], a[2] + s * e[2]];
    dist3(p, foot)
}

// ---------------------------------------------------------------- one curve

#[derive(Clone, Copy)]
struct Pt {
    t: f64,
    p: [f64; 3],
    d: [f64; 3],
}

/// `P(t)`, if the curve can be evaluated there.
pub(super) fn curve_point(c: &CurveDef, t: f64) -> Option<[f64; 3]> {
    point(c, t).ok().map(|p| p.p)
}

/// `P(t)` and `T(t)`; a NURBS evaluator that clamps `t` is an error.
fn point(c: &CurveDef, t: f64) -> Result<Pt, SampleError> {
    let r = if let Some(a) = c.as_analytic() {
        a.eval(t, 1)
    } else if let Some(n) = c.as_nurbs() {
        n.eval(t, 1)
    } else {
        Err(EvalError::Inconsistent)
    };
    let fail = SampleError::CurveEval { t };
    let d = r.map_err(|_| fail)?;
    if d.t.to_bits() != t.to_bits() {
        return Err(fail);
    }
    let d1 = d.d1.ok_or(fail)?;
    let all = [d.p[0], d.p[1], d.p[2], d1[0], d1[1], d1[2]];
    if !all.iter().all(|x| x.is_finite()) {
        return Err(fail);
    }
    Ok(Pt { t, p: d.p, d: d1 })
}

/// Chordal and angular errors of the segment `(l, r)` with check points `qs`.
fn errors(l: &Pt, r: &Pt, qs: [&Pt; 3]) -> Result<(f64, f64), SampleError> {
    let mut em = 0.0;
    let mut ea = angle(l.d, r.d);
    for q in qs {
        let d = seg_dist(q.p, l.p, r.p).ok_or(SampleError::CurveEval { t: q.t })?;
        em = larger(em, d);
        ea = larger(ea, angle(l.d, q.d));
        ea = larger(ea, angle(q.d, r.d));
    }
    Ok((em, ea))
}

/// A corner of a spline (`from` and `to` are the same), or where it stands still.
#[derive(Clone, Copy)]
struct Stop {
    from: f64,
    to: f64,
    before: Option<[f64; 3]>,
    after: Option<[f64; 3]>,
}

/// A NURBS curve, looked at span by span.
struct Spline<'a> {
    n: &'a NurbsCurve,
    axis: Axis<'a>,
    /// The largest coordinate of a control point.
    size: f64,
}

impl<'a> Spline<'a> {
    fn of(n: &'a NurbsCurve) -> Self {
        let axis = Axis { knots: n.knots().as_slice(), degree: n.degree(), lo: n.domain().0, period: None };
        Spline { n, axis, size: n.ctrl().iter().flatten().fold(0.0, |m, &x| larger(m, abs(x))) }
    }

    /// Where the curve has a corner or stands still, in order; none when that cannot be told.
    fn stops(&self) -> Vec<Stop> {
        self.look_for_stops().unwrap_or_default()
    }

    fn look_for_stops(&self) -> Option<Vec<Stop>> {
        let mut out = Vec::new();
        let (mut before, mut still) = (None, None);
        let (_, end) = self.n.domain();
        for (k, w) in self.axis.knots.windows(2).enumerate().skip(self.axis.degree) {
            let &[a, b] = w else { continue };
            if a >= end {
                break;
            }
            if a >= b {
                continue;
            }
            let steps = self.steps(&self.piece(k, [a, b], [0.0; 3])?);
            let (Some(&first), Some(&last)) = (steps.first(), steps.last()) else {
                still = still.or(Some(a));
                continue;
            };
            let often = self.n.knots().multiplicities().iter().any(|&(t, m)| t == a && m >= self.n.degree());
            let turned = before.is_some_and(|d| angle(d, first) > KINK);
            if still.is_some() || (before.is_some() && (often || turned)) {
                out.push(Stop { from: still.take().unwrap_or(a), to: a, before, after: Some(first) });
            }
            before = Some(last);
        }
        if let Some(from) = still {
            out.push(Stop { from, to: end, before, after: None });
        }
        Some(out)
    }

    /// The control points of the piece on `[a, b]` of the knot span `k`, relative to `from`.
    fn piece(&self, k: usize, [a, b]: [f64; 2], from: [f64; 3]) -> Option<Vec<[f64; 3]>> {
        let p = self.n.degree();
        let first = k.checked_sub(p)?;
        let ctrl = self.n.ctrl().get(first..=k)?;
        let mut out = vec![[0.0; 3]; p + 1];
        let mut weights = vec![1.0; p + 1];
        let own = match self.n.weights() {
            None => None,
            Some(w) => Some(w.get(first..=k).filter(|w| w.iter().all(|&w| w > 0.0))?),
        };
        let weight = |i: usize| own.and_then(|w| w.get(i)).copied().unwrap_or(1.0);
        let mut row = [0.0; MAX_DEGREE + 1];
        let row = row.get_mut(..=p)?;
        if own.is_some() {
            for (i, x) in row.iter_mut().enumerate() {
                *x = weight(i);
            }
            restrict(self.axis.knots, k, row, [a, b], |m, x| {
                *weights.get_mut(m)? = x;
                Some(())
            })?;
        }
        for c in 0..3 {
            for (i, (x, q)) in row.iter_mut().zip(ctrl).enumerate() {
                *x = weight(i) * (q[c] - from[c]);
            }
            restrict(self.axis.knots, k, row, [a, b], |m, x| {
                out.get_mut(m)?[c] = x / *weights.get(m)?;
                Some(())
            })?;
        }
        Some(out)
    }

    /// The directions from each of these control points to the next that is apart from it.
    fn steps(&self, points: &[[f64; 3]]) -> Vec<[f64; 3]> {
        let least = ROUNDING * self.size;
        let mut out = Vec::with_capacity(points.len());
        let mut last = points.first().copied();
        for &q in points.iter().skip(1) {
            let Some(p) = last else { break };
            let d = sub(q, p);
            if d.iter().any(|&x| abs(x) > least) {
                out.push(d);
                last = Some(q);
            }
        }
        out
    }

    /// The tangent at `t` from the part of the curve before or after it, where that does not stand still.
    fn beside(&self, t: f64, after: bool) -> Option<[f64; 3]> {
        let count = self.axis.knots.iter().take_while(|&&x| if after { x <= t } else { x < t }).count();
        let k = count.checked_sub(1)?;
        let (a, b) = (*self.axis.knots.get(k)?, *self.axis.knots.get(k + 1)?);
        let steps = self.steps(&self.piece(k, if after { [t, b] } else { [a, t] }, [0.0; 3])?);
        if after {
            steps.first().copied()
        } else {
            steps.last().copied()
        }
    }

    /// Bounds on the chordal and the angular error of the segment `(l, r)`; infinite when there is none.
    fn errors(&self, l: &Pt, r: &Pt, params: &EdgeTessParams) -> (f64, f64) {
        let mut look = Look { s: self, l, r, params, reached: (0.0, 0.0), out: (0.0, 0.0) };
        let all = self.axis.pieces(l.t, r.t).iter().try_for_each(|p| look.at(p.span, p.ends, 0));
        match all {
            Some(()) if look.out.1 > core::f64::consts::FRAC_PI_2 => (look.out.0, f64::INFINITY),
            Some(()) if !(look.out.0.is_nan() || look.out.1.is_nan()) => look.out,
            _ => (f64::INFINITY, f64::INFINITY),
        }
    }
}

/// One segment of a spline.
struct Look<'a> {
    s: &'a Spline<'a>,
    l: &'a Pt,
    r: &'a Pt,
    params: &'a EdgeTessParams,
    /// Errors that a point of the curve has.
    reached: (f64, f64),
    out: (f64, f64),
}

impl Look<'_> {
    fn at(&mut self, k: usize, [a, b]: [f64; 2], halved: u32) -> Option<()> {
        let from = self.l.p;
        let points = self.s.piece(k, [a, b], from)?;
        let chord = sub(self.r.p, from);
        let off = points.iter().map(|&q| seg_dist(q, [0.0; 3], chord)).collect::<Option<Vec<_>>>()?;
        let steps = self.s.steps(&points);
        let turns: Vec<f64> = steps.iter().map(|&d| larger(angle(self.l.d, d), angle(d, self.r.d))).collect();
        // The first and the last control point are points of the curve, and so are the directions there.
        let ends = |v: &[f64]| v.first().iter().chain(&v.last()).fold(0.0, |m, &&x| larger(m, x));
        self.reached = (larger(self.reached.0, ends(&off)), larger(self.reached.1, ends(&turns)));
        let most = |v: &[f64]| v.iter().fold(0.0, |m, &x| larger(m, x));
        let (far, turn) = (most(&off), most(&turns));
        let near = |x: f64, reached: f64, tolerance: f64| x <= NEAR * reached || x <= FINE * tolerance;
        let enough =
            near(far, self.reached.0, self.params.chordal_m) && near(turn, self.reached.1, self.params.angular_rad);
        let mid = 0.5 * (a + b);
        if enough || halved >= LOOKS || !(a < mid && mid < b) {
            self.out = (larger(self.out.0, far), larger(self.out.1, turn));
            return Some(());
        }
        self.at(k, [a, mid], halved + 1)?;
        self.at(k, [mid, b], halved + 1)
    }
}

/// Samples `range` of `curve` by the pinned bisection (module docs). Pure: the result
/// depends on the curve, the range and the parameters only.
pub fn sample_curve(curve: &CurveDef, range: [f64; 2], params: &EdgeTessParams) -> Result<CurveSamples, SampleError> {
    params.check()?;
    let [t0, t1] = range;
    if !(t0.is_finite() && t1.is_finite() && t0 < t1) {
        return Err(SampleError::BadRange);
    }
    let a = point(curve, t0)?;
    let b = point(curve, t1)?;
    let mut out = CurveSamples {
        t: vec![t0],
        points: vec![a.p],
        within_tolerance: true,
        achieved_m: 0.0,
        achieved_rad: 0.0,
        segment_m: Vec::new(),
    };
    let spline = curve.as_nurbs().map(Spline::of);
    let ellipse = matches!(curve.as_analytic(), Some(AnalyticCurve::Ellipse(_)));
    let mut stack: Vec<(Pt, Pt, u32)> = Vec::new();
    let at = |t: f64, d: Option<[f64; 3]>| point(curve, t).map(|p| Pt { d: d.unwrap_or(p.d), ..p });
    let beside = |t: f64, after: bool| spline.as_ref().and_then(|s| s.beside(t, after));
    let mut l = Pt { d: beside(t0, true).unwrap_or(a.d), ..a };
    let mut open = true;
    for s in spline.iter().flat_map(|s| s.stops()) {
        if s.to <= t0 || s.from >= t1 {
            continue;
        }
        if s.from > t0 {
            stack.push((l, at(s.from, s.before)?, 0));
        }
        if s.to >= t1 {
            open = false;
            break;
        }
        l = at(s.to, s.after)?;
    }
    if open {
        stack.push((l, Pt { d: beside(t1, false).unwrap_or(b.d), ..b }, 0));
    }
    stack.reverse();
    while let Some((l, r, depth)) = stack.pop() {
        let tm = (l.t + r.t) * 0.5;
        let m = point(curve, tm)?;
        let (em, ea) = match &spline {
            Some(s) => s.errors(&l, &r, params),
            None => {
                let (q1, q3) = (point(curve, (l.t + tm) * 0.5)?, point(curve, (tm + r.t) * 0.5)?);
                errors(&l, &r, [&q1, &m, &q3])?
            }
        };
        let pass = em <= params.chordal_m && ea <= params.angular_rad && !(ellipse && ea > ELLIPSE_TURN);
        let splittable = l.t < tm && tm < r.t;
        if pass || depth >= params.max_depth || !splittable {
            if !pass {
                out.within_tolerance = false;
            }
            out.segment_m.push(em);
            out.achieved_m = larger(out.achieved_m, em);
            out.achieved_rad = larger(out.achieved_rad, ea);
            if out.t.len() >= params.max_samples {
                return Err(SampleError::TooManySamples { limit: params.max_samples });
            }
            out.t.push(r.t);
            out.points.push(r.p);
        } else {
            stack.push((m, r, depth + 1));
            stack.push((l, m, depth + 1));
        }
    }
    if !open {
        // It stands still up to its end: the last sample is that end, or the whole edge is one point.
        match (out.t.last_mut(), out.points.last_mut()) {
            (Some(t), Some(p)) if *t > t0 => (*t, *p) = (t1, b.p),
            _ => {
                out.t.push(t1);
                out.segment_m.push(0.0);
                out.points.push(b.p);
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- surface gap

enum Gap {
    Measured(f64),
    UpperBound(f64),
    Unmeasured,
}

fn surface_gap(on: &Inverter<'_>, q: [f64; 3]) -> Gap {
    let g = match on {
        Inverter::A(a) => match a.invert(q) {
            Ok(f) => Gap::Measured(f.distance),
            Err(_) => Gap::Unmeasured,
        },
        Inverter::N(n) => match n.invert(q) {
            Ok(i) => match i.status {
                Status::Certified { .. } => Gap::Measured(i.distance),
                Status::Unresolved { .. } => Gap::UpperBound(i.distance),
            },
            Err(InvertError::NonConvergence { best }) => Gap::UpperBound(best.distance),
            Err(_) => Gap::Unmeasured,
        },
    };
    match g {
        Gap::Measured(d) | Gap::UpperBound(d) if !(d.is_finite() && d >= 0.0) => Gap::Unmeasured,
        g => g,
    }
}

// ---------------------------------------------------------------- coedge uv

fn imported_uv(p: &Curve2, t: f64) -> Result<[f64; 2], UvError> {
    let fail = UvError::PcurveEval { t };
    if let Some(n) = p.as_nurbs() {
        let d = n.eval(t, 0).map_err(|_| fail)?;
        if d.t.to_bits() != t.to_bits() {
            return Err(fail);
        }
        return Ok([d.p[0], d.p[1]]);
    }
    pcurve_point(p, t).map_err(|_| fail)
}

/// Linear interpolation of a derived polyline at the samples `ts` (all in coedge order);
/// `sign` is 1 for a `Same` and -1 for a `Reversed` coedge, so `sign * t` never decreases.
fn derived_uv(uv: &[[f64; 2]], pt: &[f64], ts: &[f64], sign: f64) -> Result<Vec<[f64; 2]>, UvError> {
    let mut out = Vec::with_capacity(ts.len());
    let mut i = 0usize;
    for &t in ts {
        let s = sign * t;
        let outside = UvError::OutsideTrim { t };
        let first = pt.first().ok_or(outside)?;
        if s < sign * *first {
            return Err(outside);
        }
        while i + 1 < pt.len() && pt.get(i + 1).is_some_and(|&x| sign * x < s) {
            i += 1;
        }
        let (si, ui) = match (pt.get(i), uv.get(i)) {
            (Some(&x), Some(&u)) => (sign * x, u),
            _ => return Err(outside),
        };
        if si == s {
            out.push(ui);
            continue;
        }
        let (sj, uj) = match (pt.get(i + 1), uv.get(i + 1)) {
            (Some(&x), Some(&u)) => (sign * x, u),
            _ => return Err(outside),
        };
        if sj == s {
            out.push(uj);
            continue;
        }
        if !(si < s && s < sj) {
            return Err(outside);
        }
        let f = (s - si) / (sj - si);
        let p = [ui[0] + (uj[0] - ui[0]) * f, ui[1] + (uj[1] - ui[1]) * f];
        if !(p[0].is_finite() && p[1].is_finite()) {
            return Err(UvError::NonFinite { t });
        }
        out.push(p);
    }
    Ok(out)
}

fn coedge_uv(
    trim: &Result<TrimCurve, PcurveError>,
    ts: &[f64],
    sign: f64,
    off: [f64; 2],
) -> Result<Vec<[f64; 2]>, UvError> {
    let raw = match trim {
        Err(e) => return Err(UvError::Pcurve(*e)),
        Ok(TrimCurve::Imported(p)) => ts.iter().map(|&t| imported_uv(p, t)).collect::<Result<Vec<_>, _>>()?,
        Ok(TrimCurve::Derived { uv, t, .. }) => derived_uv(uv, t, ts, sign)?,
    };
    let mut out = Vec::with_capacity(raw.len());
    for (p, &t) in raw.into_iter().zip(ts) {
        let q = [p[0] + off[0], p[1] + off[1]];
        if !(q[0].is_finite() && q[1].is_finite()) {
            return Err(UvError::NonFinite { t });
        }
        out.push(q);
    }
    Ok(out)
}

// ---------------------------------------------------------------- the body

/// Samples every edge of `body` once and maps the samples into every coedge's chart (module
/// docs). `pcurves` must be [`derive_pcurves`](crate::derive_pcurves) of this body; the
/// caller chooses its tolerance.
pub fn tessellate_edges(body: &Body, pcurves: &Pcurves, params: &EdgeTessParams) -> Result<EdgeTess, EdgeTessError> {
    tessellate_edges_finer(body, pcurves, params, &[])
}

/// The vertices at which two loops of a face touch without sharing one (module docs), each with the one that
/// stands for it.
fn touching(body: &Body) -> BTreeMap<usize, usize> {
    let mut of: BTreeMap<usize, usize> = BTreeMap::new();
    let root = |of: &BTreeMap<usize, usize>, mut v: usize| {
        while let Some(&w) = of.get(&v) {
            v = w;
        }
        v
    };
    let id = |v: usize| body.vertices().get(v).map(|v| v.id());
    for f in body.faces().iter().filter(|f| f.loops().len() > 1) {
        // (point, loop, vertex), along x.
        let mut at: Vec<([f64; 3], usize, usize)> = Vec::new();
        for (j, l) in f.loops().iter().enumerate() {
            let uses = body.r#loop(*l).map_or(&[][..], |l| l.coedges());
            for e in uses.iter().filter_map(|&c| body.edge(body.coedge(c)?.edge())) {
                for v in [e.start(), e.end()] {
                    at.extend(body.vertex(v).map(|x| (x.point(), j, v.index())));
                }
            }
        }
        at.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]).then(a.0[1].total_cmp(&b.0[1])).then(a.2.cmp(&b.2)));
        at.dedup_by_key(|x| (x.1, x.2));
        for (k, a) in at.iter().enumerate() {
            for b in at.iter().skip(k + 1).take_while(|b| b.0[0] - a.0[0] <= TOUCH_TOL_M) {
                let near = dist3(a.0, b.0).is_some_and(|d| d <= TOUCH_TOL_M);
                let (p, q) = (root(&of, a.2), root(&of, b.2));
                if near && a.1 != b.1 && p != q {
                    let (low, high) = if id(p) < id(q) { (p, q) } else { (q, p) };
                    of.insert(high, low);
                }
            }
        }
    }
    let all: Vec<usize> = of.keys().copied().collect();
    all.into_iter().map(|v| (v, root(&of, v))).collect()
}

/// As [`tessellate_edges`], with a smaller chordal tolerance of their own for edges that have one at their place.
pub(super) fn tessellate_edges_finer(
    body: &Body,
    pcurves: &Pcurves,
    params: &EdgeTessParams,
    finer: &[Option<f64>],
) -> Result<EdgeTess, EdgeTessError> {
    params.check()?;
    let n_edges = body.edges().len();
    if pcurves.curves.len() != body.coedges().len() || pcurves.charts.len() != body.faces().len() {
        return Err(EdgeTessError::PcurvesMismatch);
    }
    for (f, c) in body.faces().iter().zip(&pcurves.charts) {
        if f.loops().len() != c.loop_offsets.len() {
            return Err(EdgeTessError::PcurvesMismatch);
        }
    }

    // Coedges of every edge, ascending coedge order.
    let mut inverters: BTreeMap<FaceIx, Inverter<'_>> = BTreeMap::new();
    let mut of_edge: Vec<Vec<CoedgeIx>> = vec![Vec::new(); n_edges];
    for (k, c) in body.coedges().iter().enumerate() {
        let slot = of_edge.get_mut(c.edge().index()).ok_or(EdgeTessError::PcurvesMismatch)?;
        slot.push(CoedgeIx::at(k));
    }

    let mut order: Vec<usize> = (0..n_edges).collect();
    let ids: Vec<&TopologyId> = body.edges().iter().map(|e| e.id()).collect();
    order.sort_by(|&a, &b| ids.get(a).cmp(&ids.get(b)));

    let touching = touching(body);
    let one = |v: VertexIx| touching.get(&v.index()).map_or(v, |&k| VertexIx::at(k));
    let mut vertex_of: Vec<Option<u64>> = vec![None; body.vertices().len()];
    let mut points: Vec<[f64; 3]> = Vec::new();
    let mut reports: Vec<EdgeReport> = Vec::new();
    let mut slots: Vec<Option<EdgeSamples>> = vec![None; n_edges];
    let of = |e: usize| {
        let chordal_m = finer.get(e).copied().flatten().unwrap_or(params.chordal_m);
        EdgeTessParams { chordal_m, ..*params }
    };
    let limit = params.max_samples;
    let too_many = EdgeTessError::Sample(SampleError::TooManySamples { limit });

    for &e in &order {
        let edge = body.edges().get(e).ok_or(EdgeTessError::PcurvesMismatch)?;
        let eix = EdgeIx::at(e);
        let range = edge.param_range();
        let (vs, ve) = (one(edge.start()), one(edge.end()));
        let pv = |v: VertexIx| body.vertex(v).map(|x| x.point());
        let (ps, pe) = match (pv(vs), pv(ve)) {
            (Some(a), Some(b)) => (a, b),
            _ => return Err(EdgeTessError::PcurvesMismatch),
        };

        let sampled = match edge.curve() {
            None => {
                reports.push(EdgeReport::NoEdgeCurve { edge: eix });
                None
            }
            Some(c) => match sample_curve(c, range, &of(e)) {
                Ok(s) => Some(s),
                Err(SampleError::CurveEval { t }) => {
                    reports.push(EdgeReport::CurveEval { edge: eix, t });
                    None
                }
                Err(err) => return Err(err.into()),
            },
        };
        let (ts, curve_pts, achieved_m, achieved_rad, vertex_gap_m) = match &sampled {
            Some(s) => {
                if !s.within_tolerance {
                    reports.push(EdgeReport::EdgeTolerance {
                        edge: eix,
                        achieved_m: s.achieved_m,
                        achieved_rad: s.achieved_rad,
                    });
                }
                let first = s.points.first().copied();
                let last = s.points.last().copied();
                let gap = match (first, last) {
                    (Some(a), Some(b)) => match (dist3(a, ps), dist3(b, pe)) {
                        (Some(x), Some(y)) => larger(x, y),
                        _ => f64::INFINITY,
                    },
                    _ => f64::INFINITY,
                };
                if gap > ON_CURVE_TOL_M {
                    reports.push(EdgeReport::VertexOffCurve { edge: eix, gap_m: gap });
                }
                // The chords end at the vertices, not on the curve.
                let gap = if gap > ON_CURVE_TOL_M { gap } else { 0.0 };
                (s.t.clone(), s.points.clone(), s.achieved_m + gap, s.achieved_rad, gap)
            }
            None => (vec![range[0], range[1]], vec![ps, pe], f64::INFINITY, f64::INFINITY, f64::INFINITY),
        };

        // Vertex indices: ends share the body vertex, interior samples get new indices.
        let n = ts.len();
        let mut vix: Vec<u64> = Vec::with_capacity(n);
        let mut mesh_pts: Vec<[f64; 3]> = Vec::with_capacity(n);
        for (k, p) in curve_pts.iter().enumerate() {
            let end = if k == 0 {
                Some((vs, ps))
            } else if k + 1 == n {
                Some((ve, pe))
            } else {
                None
            };
            let ix = match end {
                Some((v, vp)) => {
                    let slot = vertex_of.get_mut(v.index()).ok_or(EdgeTessError::PcurvesMismatch)?;
                    match *slot {
                        Some(ix) => ix,
                        None => {
                            if points.len() >= limit {
                                return Err(too_many);
                            }
                            let ix = points.len() as u64;
                            points.push(vp);
                            *slot = Some(ix);
                            ix
                        }
                    }
                }
                None => {
                    if points.len() >= limit {
                        return Err(too_many);
                    }
                    let ix = points.len() as u64;
                    points.push(*p);
                    ix
                }
            };
            mesh_pts.push(match end {
                Some((_, vp)) => vp,
                None => *p,
            });
            vix.push(ix);
        }

        // Surface gap against every distinct face of the edge's coedges.
        let mut faces: Vec<FaceIx> = Vec::new();
        for &c in of_edge.get(e).map(Vec::as_slice).unwrap_or(&[]) {
            let f = body.coedge(c).and_then(|c| body.r#loop(c.r#loop())).map(|l| l.face());
            if let Some(f) = f {
                if !faces.contains(&f) {
                    faces.push(f);
                }
            }
        }
        faces.sort();
        let mut max_gap: Option<f64> = Some(0.0);
        let mut upper = false;
        for &f in &faces {
            let surf = body.face(f).and_then(|x| Surf::of(x.surface()));
            let on = surf.map(|s| &*inverters.entry(f).or_insert_with(|| Inverter::of(s)));
            let mut ok = surf.is_some();
            if let Some(on) = on {
                for &q in &mesh_pts {
                    match surface_gap(on, q) {
                        Gap::Measured(d) => max_gap = max_gap.map(|m| larger(m, d)),
                        Gap::UpperBound(d) => {
                            upper = true;
                            max_gap = max_gap.map(|m| larger(m, d));
                        }
                        Gap::Unmeasured => ok = false,
                    }
                }
            }
            if !ok {
                max_gap = None;
                reports.push(EdgeReport::GapUnmeasured { edge: eix, face: f });
            }
        }
        if faces.is_empty() {
            max_gap = None;
        }

        let slot = slots.get_mut(e).ok_or(EdgeTessError::PcurvesMismatch)?;
        *slot = Some(EdgeSamples {
            edge: eix,
            t: ts,
            vertex_ix: vix,
            achieved_m,
            achieved_rad,
            segment_m: sampled.map_or_else(|| vec![f64::INFINITY], |s| s.segment_m),
            vertex_gap_m,
            max_surface_gap_m: max_gap,
            gap_upper_bound: upper,
        });
    }
    let edges: Vec<EdgeSamples> =
        slots.into_iter().collect::<Option<Vec<_>>>().ok_or(EdgeTessError::PcurvesMismatch)?;

    // Coedge uv in each face's chart.
    let mut coedges: Vec<CoedgeUv> = Vec::with_capacity(body.coedges().len());
    for (k, (c, trim)) in body.coedges().iter().zip(&pcurves.curves).enumerate() {
        let es = edges.get(c.edge().index()).ok_or(EdgeTessError::PcurvesMismatch)?;
        let reversed = c.sense() == Sense::Reversed;
        let (mut ts, mut vix) = (es.t.clone(), es.vertex_ix.clone());
        if reversed {
            ts.reverse();
            vix.reverse();
        }
        let l = body.r#loop(c.r#loop()).ok_or(EdgeTessError::PcurvesMismatch)?;
        let face = body.face(l.face()).ok_or(EdgeTessError::PcurvesMismatch)?;
        let pos = face.loops().iter().position(|&x| x == c.r#loop()).ok_or(EdgeTessError::PcurvesMismatch)?;
        let off = pcurves
            .charts
            .get(l.face().index())
            .and_then(|ch| ch.loop_offsets.get(pos))
            .copied()
            .ok_or(EdgeTessError::PcurvesMismatch)?;
        let sign = if reversed { -1.0 } else { 1.0 };
        let uv = coedge_uv(trim, &ts, sign, off);
        coedges.push(CoedgeUv { coedge: CoedgeIx::at(k), vertex_ix: vix, uv });
    }

    Ok(EdgeTess { edges, coedges, points, reports })
}
