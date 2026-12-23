//! Edge and trim curves of nominal faces. Spec node `KRN.CONS.DERIV.EDGE`.
//!
//! [`EdgeCurves`] is a [`Construction`] with one input, a [`Nominal`], in three variants:
//!
//! - [`EdgeCurves::brep_edge`]: one edge of a body, as a polyline;
//! - [`EdgeCurves::face_loops`]: the boundary loops of a face, outer loop first;
//! - [`EdgeCurves::mesh_edges`]: the rim and the sharp edges of a triangle mesh.
//!
//! # B-rep edges
//!
//! The polyline runs from the start vertex of the edge to its end vertex, whose stored points it takes
//! bit for bit; every other point is the exact curve at the parameter given with it. The curve itself is
//! not copied: the edge ID, the parameter range and the digest of the body name it.
//!
//! **The chordal tolerance is proven, not sampled.** A piece of the curve between two parameters is
//! accepted when an upper bound on its distance from the chord is at most `chord_tol`:
//!
//! - line: 0;
//! - circle of radius `r` over an angle `h <= pi`: the height of the arc, `2 r sin^2(h / 4)`;
//! - ellipse with the longer half axis `a`: `a h^2 / 8`, the bound for a curve whose second derivative
//!   is at most `a`;
//! - NURBS: the largest distance of a control point of the piece from the chord. The piece is one Bézier
//!   curve (it has no knot inside), its control points are computed by blossoming, and with positive
//!   weights the curve lies in their convex hull.
//!
//! To this come the distance of the edge vertices from the ends of the curve, where a piece ends at one,
//! and an allowance for rounding. A piece that is not accepted is halved. NURBS pieces start at the
//! knots, arcs at quarter turns or less. After [`MAX_DEPTH`] halvings the tolerance cannot be
//! reached and the construction is ill-conditioned ([`Measure::ChordDepth`]). As soon as the result is sure
//! to have more points than allowed ([`EdgeCurves::at_most`]) it ends with [`ConstructError::TooMany`]. An
//! edge whose vertex is farther than `chord_tol` from its curve is a [`Agreement::EndVertex`] mismatch.
//!
//! # Loops
//!
//! One closed polyline for each loop: the one marked outer first, the others by loop ID. The first point
//! is not repeated. Each is oriented so that the face lies to its left, seen against the outward normal.
//! `GEO.CAD.TOPO` has that as its convention, and here it is measured as well: the chart of the face is
//! classified (`GEO.CAD.TOPO.TRIM`) just beside the loop, and a loop that runs the other way is turned.
//! Where that cannot be decided the convention stands and [`Curve::left_checked`] is false. That is so on
//! every face that closes on itself in one direction (cylinder, cone, sphere): there
//! the direction of the loops is what tells inside from outside, so it cannot be tested by it.
//! An edge without a curve whose two vertices are one point (the pole of a sphere) adds no point.
//!
//! # Mesh edges
//!
//! Triangles with a repeated vertex count for nothing. The edges of the others go into a list sorted by
//! their vertex indices `(lo, hi)`. An edge of one triangle is a boundary edge; one of two triangles is
//! a feature edge when the angle between the two normals is at least `dihedral_min`; one of more than
//! two is non-manifold and is returned as a kind of its own, not left out in silence. An edge beside a
//! triangle of zero area has no angle: [`Curves::undecided`] counts those.
//!
//! The edges of each kind are chained into maximal polylines: take the smallest unused edge, and go on
//! from its `hi` end, then from its `lo` end, as long as exactly two edges of that kind meet at the
//! vertex. The polylines are in the order of their smallest edges, boundary before feature before
//! non-manifold. A feature or non-manifold polyline runs in the direction `lo` to `hi` of its smallest
//! edge; a boundary polyline so that the triangle beside that edge is on its left. A closed one starts at
//! the `lo` end of that edge, or at the one vertex where more than two edges meet, and does not repeat its
//! first vertex.
//!
//! D0, KNP-1: no FMA, no hash maps, transcendentals from `fid_num::f`.
use std::collections::BTreeMap;
use std::f64::consts::{FRAC_PI_2, PI};
use std::fmt::Write as _;
use std::sync::Arc;

use fid_geo_cad::{
    classify_uv, derive_pcurves, Body, CurveDef, CurveParams, Edge, EntityIx, FaceIx, Loop, Sense, TopologyId,
    TrimClass, TrimIndex, TrimRule, DEFAULT_TOL_M,
};
use fid_geo_nurbs::{Curve as _, NurbsCurve};
use fid_geo_types::Mesh;
use fid_num::NumError;
use fid_types::Digest;

use crate::compound::{bad, numbers, wrong, Geometry, Kind};
use crate::contract::*;
use crate::deriv_spt::face_ix;
use crate::nominal::{go_on, topology_id, Nominal, Stop};

/// One edge of a body.
pub const BREP_EDGE: &str = "construct.extract_edge.brep_edge@1.0.0";
/// The boundary loops of a face.
pub const FACE_LOOPS: &str = "construct.extract_edge.face_loops@1.0.0";
/// The rim and the sharp edges of a mesh.
pub const MESH_EDGES: &str = "construct.extract_edge.mesh_edges@1.0.0";
/// The most halvings of one piece of a curve.
pub const MAX_DEPTH: u32 = 30;
/// The most points of one result, if the caller sets no smaller limit.
pub const MAX_POINTS: usize = 1 << 20;

type V3 = [f64; 3];

/// What a polyline was made from.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    /// An edge of the body over this range of its curve.
    Edge {
        /// The edge.
        edge: TopologyId,
        /// The parameter range of its curve.
        range: [f64; 2],
        /// The kind of the curve.
        curve: CurveKind,
        /// The parameter of each point.
        params: Vec<f64>,
    },
    /// A loop of the face.
    Loop {
        /// The loop.
        id: TopologyId,
        /// Whether the body marks it as the outer one.
        outer: bool,
        /// Its edges in the order of the polyline.
        edges: Vec<TopologyId>,
    },
    /// Edges of a mesh.
    Mesh {
        /// Which edges.
        kind: MeshEdge,
        /// The vertex index of each point.
        vertices: Vec<u64>,
    },
}

/// The kind of the exact curve of an edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CurveKind {
    /// A straight line.
    Line,
    /// A circle.
    Circle,
    /// An ellipse.
    Ellipse,
    /// A NURBS curve.
    Nurbs,
}

impl CurveKind {
    /// Every kind.
    pub const ALL: [CurveKind; 4] = [CurveKind::Line, CurveKind::Circle, CurveKind::Ellipse, CurveKind::Nurbs];

    /// The stable wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            CurveKind::Line => "line",
            CurveKind::Circle => "circle",
            CurveKind::Ellipse => "ellipse",
            CurveKind::Nurbs => "nurbs",
        }
    }
}

/// The kinds of a mesh edge, in the order of the result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MeshEdge {
    /// One triangle uses it.
    Boundary,
    /// Two triangles use it, and they meet at the asked angle or a larger one.
    Feature,
    /// More than two triangles use it.
    NonManifold,
}

impl MeshEdge {
    /// Every kind.
    pub const ALL: [MeshEdge; 3] = [MeshEdge::Boundary, MeshEdge::Feature, MeshEdge::NonManifold];

    /// The stable wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            MeshEdge::Boundary => "boundary",
            MeshEdge::Feature => "feature",
            MeshEdge::NonManifold => "non_manifold",
        }
    }
}

/// One extracted curve.
#[derive(Debug, Clone, PartialEq)]
pub struct Curve {
    /// Where it comes from.
    pub source: Source,
    /// The points of the polyline, metres.
    pub points: Vec<V3>,
    /// Whether the last point is joined to the first, which is then not repeated.
    pub closed: bool,
    /// The proven bound on the distance between the curve and the polyline, metres; 0 for a mesh, whose
    /// edges are straight.
    pub chord_error: f64,
    /// For a loop, whether the side of the face was measured; true for the rest.
    pub left_checked: bool,
}

/// The extracted curves in their documented order.
#[derive(Debug, Clone, PartialEq)]
pub struct Curves {
    /// The curves.
    pub curves: Vec<Curve>,
    /// Mesh edges beside a triangle without area, whose angle is not known.
    pub undecided: u64,
}

impl Curves {
    /// The output digest of a construction with this result.
    pub fn digest(&self) -> Digest {
        ConstructedElement::compound(Geometry::EdgeCurves(self.clone())).digest()
    }

    pub(crate) fn encode(&self, out: &mut String) {
        let _ = write!(out, "{}:{}:", self.curves.len(), self.undecided);
        for c in &self.curves {
            match &c.source {
                Source::Edge { edge, range, curve, params } => {
                    let _ = write!(out, "e{}:", curve.as_str());
                    topology_id(out, edge);
                    numbers(out, range);
                    let _ = write!(out, "{}:", params.len());
                    numbers(out, params);
                }
                Source::Loop { id, outer, edges } => {
                    out.push(if *outer { 'o' } else { 'l' });
                    topology_id(out, id);
                    let _ = write!(out, "{}:", edges.len());
                    for e in edges {
                        topology_id(out, e);
                    }
                }
                Source::Mesh { kind, vertices } => {
                    let _ = write!(out, "m{}:{}:", kind.as_str(), vertices.len());
                    for v in vertices {
                        let _ = write!(out, "{v};");
                    }
                }
            }
            out.push(if c.closed { 'c' } else { '-' });
            out.push(if c.left_checked { 'k' } else { '-' });
            numbers(out, &[c.chord_error]);
            let _ = write!(out, "{}:", c.points.len());
            for p in &c.points {
                numbers(out, p);
            }
        }
    }
}

/// The construction. Built from the element that holds the nominal geometry.
#[derive(Debug, Clone)]
pub struct EdgeCurves {
    declared: Declared,
    params: ConstructParams,
    most: usize,
    stop: Option<Stop>,
}

/// What the work is done under.
#[derive(Clone, Copy)]
struct Work<'a> {
    /// The chordal tolerance, metres.
    tol: f64,
    /// The most points of the whole result.
    most: usize,
    stop: Option<&'a Stop>,
}

impl Work<'_> {
    fn go_on(&self) -> Result<(), ConstructError> {
        go_on(self.stop)
    }

    fn too_many(&self) -> ConstructError {
        ConstructError::TooMany { limit: self.most }
    }
}

impl EdgeCurves {
    fn new(
        algorithm: &str,
        nominal: ElementId,
        name: &'static str,
        kind: QuantityKind,
        value: f64,
        most: f64,
    ) -> Result<Self, ConstructError> {
        if !(value.is_finite() && value > 0.0 && value <= most) {
            return Err(bad(name));
        }
        let declared =
            Declared::new(ConstructAlgorithmId::parse(algorithm)?, &[ElementRef::new(nominal, Role::new("nominal")?)])?;
        let params = ConstructParams::new(0.0, 0.0)?.with(name, kind, value)?;
        Ok(EdgeCurves { declared, params, most: MAX_POINTS, stop: None })
    }

    /// The edge of a body that the nominal names, within `chord_tol` metres.
    pub fn brep_edge(nominal: ElementId, chord_tol: f64) -> Result<Self, ConstructError> {
        Self::new(BREP_EDGE, nominal, "chord_tol", QuantityKind::Length, chord_tol, f64::MAX)
    }

    /// The loops of the face that the nominal names, within `chord_tol` metres.
    pub fn face_loops(nominal: ElementId, chord_tol: f64) -> Result<Self, ConstructError> {
        Self::new(FACE_LOOPS, nominal, "chord_tol", QuantityKind::Length, chord_tol, f64::MAX)
    }

    /// The rim of a mesh, and its edges with an angle of at least `dihedral_min` radians.
    pub fn mesh_edges(nominal: ElementId, dihedral_min: f64) -> Result<Self, ConstructError> {
        Self::new(MESH_EDGES, nominal, "dihedral_min", QuantityKind::Angle, dihedral_min, PI)
    }

    /// The same call, given up with [`ConstructError::TooMany`] as soon as the result is sure to have more
    /// than `points` points in all. As with [`EdgeCurves::until`] this decides whether there is a result,
    /// never which one, and is no part of the declaration.
    pub fn at_most(mut self, points: usize) -> Self {
        self.most = if points < MAX_POINTS { points } else { MAX_POINTS };
        self
    }

    /// The same call, given up with [`ConstructError::Cancelled`] as soon as `stop` says so. It is asked
    /// before each piece of a curve, and on a mesh after some thousand triangles or edges.
    pub fn until(mut self, stop: Arc<dyn Fn() -> bool + Send + Sync>) -> Self {
        self.stop = Some(Stop(stop));
        self
    }

    /// The parameters of this call: the only ones that it runs under.
    pub fn params(&self) -> &ConstructParams {
        &self.params
    }
}

impl Construction for EdgeCurves {
    fn declare(&self, p: &ConstructParams) -> DependencyDecl {
        DependencyDecl::new(&self.declared, p)
    }

    fn evaluate(&self, input: &Inputs<'_>, p: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        if *p != self.params {
            return Err(bad("values"));
        }
        let (_, geom) = input.iter().next().ok_or_else(|| bad("nominal"))?;
        let nominal = Nominal::of(geom).ok_or_else(|| wrong(Kind::Nominal, geom.kind(), 0))?;
        let algorithm = self.declared.algorithm().to_string();
        let work = |tol| Work { tol, most: self.most, stop: self.stop.as_ref() };
        let mut out = match (algorithm.as_str(), nominal) {
            (BREP_EDGE, Nominal::Edge { body, edge }) => {
                let Some(EntityIx::Edge(ix)) = body.lookup(edge) else {
                    return Err(ConstructError::Undefined { reason: UndefinedReason::UnknownEdge });
                };
                let e = body.edge(ix).ok_or_else(|| bad("edge"))?;
                let work = work(p.get("chord_tol", QuantityKind::Length)?);
                Curves { curves: vec![edge_curve(body, e, &work, self.most)?], undecided: 0 }
            }
            (FACE_LOOPS, Nominal::Face { body, face }) => {
                loops(body, face_ix(body, face)?, &work(p.get("chord_tol", QuantityKind::Length)?))?
            }
            (MESH_EDGES, Nominal::Mesh(mesh)) => {
                mesh_edges(mesh, p.get("dihedral_min", QuantityKind::Angle)?, &work(0.0))?
            }
            _ => return Err(bad("variant")),
        };
        for c in &mut out.curves {
            for x in c.points.iter_mut().flatten() {
                *x += 0.0;
            }
        }
        Ok(ConstructedElement::compound(Geometry::EdgeCurves(out)))
    }
}

// ---------------------------------------------------------------- edges

fn norm(v: V3) -> Result<f64, ConstructError> {
    Ok(fid_num::f::hypot(fid_num::f::hypot(v[0], v[1])?, v[2])?)
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: V3, b: V3) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// The distance of `p` from the segment `a` to `b`.
fn from_chord(p: V3, a: V3, b: V3) -> Result<f64, ConstructError> {
    let (d, e) = (sub(b, a), sub(p, a));
    let l = dot(d, d);
    let s = if l > 0.0 { dot(e, d) / l } else { 0.0 };
    let s = if s >= 1.0 {
        1.0
    } else if s > 0.0 {
        s
    } else {
        0.0
    };
    norm(sub(e, d.map(|x| x * s)))
}

/// The largest absolute coordinate.
fn size(p: V3) -> f64 {
    p.iter().fold(0.0, |m: f64, x| if x.abs() > m { x.abs() } else { m })
}

/// A curve with the pieces that the subdivision starts from.
struct Exact<'a> {
    curve: &'a CurveDef,
    kind: CurveKind,
}

impl Exact<'_> {
    fn at(&self, t: f64) -> Result<V3, ConstructError> {
        let d = match (self.curve.as_analytic(), self.curve.as_nurbs()) {
            (Some(c), _) => c.eval(t, 0),
            (None, Some(c)) => c.eval(t, 0),
            (None, None) => return Err(ConstructError::Undefined { reason: UndefinedReason::NoCurve }),
        };
        let p = d.map_err(|_| NumError::Domain { op: "construct.extract_edge", detail: "curve_parameter" })?.p;
        Ok(p)
    }

    /// The parameters between `t0` and `t1` at which a piece has to end.
    fn breaks(&self, [t0, t1]: [f64; 2]) -> Vec<f64> {
        let mut out = vec![t0];
        if let Some(c) = self.curve.as_nurbs() {
            out.extend(c.knots().multiplicities().iter().map(|(t, _)| *t).filter(|t| *t > t0 && *t < t1));
        } else if self.kind != CurveKind::Line {
            // Quarter turns; an edge has at most a few turns, and a longer one is cut into 64 pieces.
            let mut n = 1u32;
            while n < 64 && (t1 - t0) / f64::from(n) > FRAC_PI_2 {
                n += 1;
            }
            out.extend((1..n).map(|k| t0 + (t1 - t0) * (f64::from(k) / f64::from(n))));
        }
        out.push(t1);
        out
    }

    /// An upper bound on the distance of the curve between `a` and `b` from the chord `pa` to `pb`, where
    /// these are the points of the curve there. Without a knot in between.
    fn bound(&self, a: f64, b: f64, pa: V3, pb: V3) -> Result<f64, ConstructError> {
        let h = b - a;
        match self.curve.params() {
            Some(CurveParams::Line { .. }) => Ok(0.0),
            Some(CurveParams::Circle { radius, .. }) if h <= PI => {
                let s = fid_num::f::sin(h * 0.25)?;
                Ok((2.0 * radius) * (s * s))
            }
            Some(CurveParams::Circle { radius, .. }) => Ok(2.0 * radius),
            Some(CurveParams::Ellipse { semi_axis_1, semi_axis_2, .. }) => {
                let long = if semi_axis_1 >= semi_axis_2 { semi_axis_1 } else { semi_axis_2 };
                Ok(long * (h * h) * 0.125)
            }
            None => {
                let c = self.curve.as_nurbs().ok_or(ConstructError::Undefined { reason: UndefinedReason::NoCurve })?;
                let mut most = 0.0;
                for p in piece(c, a, b).ok_or_else(|| bad("knots"))? {
                    let d = from_chord(p, pa, pb)?;
                    if d > most {
                        most = d;
                    }
                }
                Ok(most)
            }
        }
    }
}

/// The control points of a NURBS curve between `a` and `b`, which have no knot between them: the `i`-th
/// is the blossom of the curve with `a` taken `p - i` times and `b` taken `i` times.
fn piece(c: &NurbsCurve, a: f64, b: f64) -> Option<Vec<V3>> {
    let (p, u) = (c.degree(), c.knots().as_slice());
    let mid = a + (b - a) * 0.5;
    // The last knot not above the middle, within the domain.
    let mut k = p;
    while k + 1 < c.ctrl().len() && *u.get(k + 1)? <= mid {
        k += 1;
    }
    let mut start = Vec::with_capacity(p + 1);
    for j in k - p..=k {
        let q = c.ctrl().get(j)?;
        let w = match c.weights() {
            Some(w) => *w.get(j)?,
            None => 1.0,
        };
        start.push([q[0] * w, q[1] * w, q[2] * w, w]);
    }
    let mut out = Vec::with_capacity(p + 1);
    for i in 0..=p {
        let mut d = start.clone();
        for r in 1..=p {
            let t = if r <= p - i { a } else { b };
            for j in (r..=p).rev() {
                let (lo, hi) = (*u.get(k - p + j)?, *u.get(k + 1 + j - r)?);
                let s = (t - lo) / (hi - lo);
                let before = *d.get(j - 1)?;
                let slot = d.get_mut(j)?;
                for (x, y) in slot.iter_mut().zip(before) {
                    *x = (1.0 - s) * y + s * *x;
                }
            }
        }
        let q = d.get(p)?;
        if q[3] <= 0.0 || q[3].is_nan() {
            return None;
        }
        out.push([q[0] / q[3], q[1] / q[3], q[2] / q[3]]);
    }
    Some(out)
}

/// The edge as a polyline of at most `room` points from its start vertex to its end vertex.
fn edge_curve(body: &Body, e: &Edge, work: &Work<'_>, room: usize) -> Result<Curve, ConstructError> {
    let tol = work.tol;
    let def = e.curve().ok_or(ConstructError::Undefined { reason: UndefinedReason::NoCurve })?;
    let kind = match def.params() {
        Some(CurveParams::Line { .. }) => CurveKind::Line,
        Some(CurveParams::Circle { .. }) => CurveKind::Circle,
        Some(CurveParams::Ellipse { .. }) => CurveKind::Ellipse,
        None => CurveKind::Nurbs,
    };
    let exact = Exact { curve: def, kind };
    let range = e.param_range();
    let vertex = |ix| body.vertex(ix).map(|v| v.point()).ok_or_else(|| bad("vertex"));
    let (va, vb) = (vertex(e.start())?, vertex(e.end())?);
    let gap = |v: V3, t: f64| -> Result<f64, ConstructError> {
        let d = norm(sub(v, exact.at(t)?))?;
        Mismatch::check(Agreement::EndVertex, d, tol)?;
        Ok(d)
    };
    let (ga, gb) = (gap(va, range[0])?, gap(vb, range[1])?);
    let (mut params, mut points) = (vec![range[0]], vec![va]);
    let mut worst = 0.0;
    let breaks = exact.breaks(range);
    // The pieces still to do, the next one last.
    let mut todo: Vec<(f64, f64, u32)> = breaks.windows(2).rev().map(|w| (w[0], w[1], 0)).collect();
    while let Some((a, b, depth)) = todo.pop() {
        work.go_on()?;
        // Each piece that is still to do gives a point at least, this one too.
        if points.len() + todo.len() >= room {
            return Err(work.too_many());
        }
        let (pa, pb) = (exact.at(a)?, exact.at(b)?);
        let mut most = 0.0;
        // Where the polyline ends at a vertex instead of the curve, the chord moves by at most the gap.
        for (g, there) in [(ga, a == range[0]), (gb, b == range[1])] {
            if there && g > most {
                most = g;
            }
        }
        let scale = if size(pa) >= size(pb) { size(pa) } else { size(pb) };
        // A straight line is its own chord: only its vertices can be beside it, and more points would not
        // change that.
        let bound = if kind == CurveKind::Line {
            most
        } else {
            (exact.bound(a, b, pa, pb)? + most) + 16.0 * f64::EPSILON * scale
        };
        let mid = a + (b - a) * 0.5;
        if bound > tol || bound.is_nan() {
            if depth >= MAX_DEPTH || !(mid > a && mid < b) {
                // The tolerance is below what the subdivision reaches.
                Condition::check(Measure::ChordDepth, tol, bound)?;
            }
            todo.push((mid, b, depth + 1));
            todo.push((a, mid, depth + 1));
            continue;
        }
        if bound > worst {
            worst = bound;
        }
        params.push(b);
        points.push(if b == range[1] { vb } else { pb });
    }
    let source = Source::Edge { edge: e.id().clone(), range, curve: kind, params };
    Ok(Curve { source, points, closed: false, chord_error: worst, left_checked: true })
}

// ---------------------------------------------------------------- loops

fn loops(body: &Body, ix: FaceIx, work: &Work<'_>) -> Result<Curves, ConstructError> {
    let none = ConstructError::Undefined { reason: UndefinedReason::NoCurve };
    let face = body.face(ix).ok_or_else(|| bad("face"))?;
    let mut list = Vec::with_capacity(face.loops().len());
    for (at, l) in face.loops().iter().enumerate() {
        list.push((at, body.r#loop(*l).ok_or_else(|| bad("loop"))?));
    }
    if list.is_empty() {
        return Err(none);
    }
    list.sort_by(|(_, a), (_, b)| b.outer().cmp(&a.outer()).then_with(|| a.id().cmp(b.id())));
    work.go_on()?;
    let trim = derive_pcurves(body, DEFAULT_TOL_M).ok().and_then(|p| TrimIndex::build(body, &p, ix).ok());
    let reversed = face.sense() == Sense::Reversed;
    let mut room = work.most;
    let mut curves = Vec::with_capacity(list.len());
    for (at, l) in list {
        let mut c = one_loop(body, l, work, &mut room)?;
        if c.points.len() < 2 {
            return Err(none);
        }
        match trim.as_ref().and_then(|t| material_left(t, at, reversed)) {
            Some(true) => {}
            Some(false) => {
                // Keep the first point, and go the other way round.
                if let Some(rest) = c.points.get_mut(1..) {
                    rest.reverse();
                }
                if let Source::Loop { edges, .. } = &mut c.source {
                    edges.reverse();
                }
            }
            None => c.left_checked = false,
        }
        curves.push(c);
    }
    Ok(Curves { curves, undecided: 0 })
}

fn one_loop(body: &Body, l: &Loop, work: &Work<'_>, room: &mut usize) -> Result<Curve, ConstructError> {
    let (mut points, mut edges, mut worst) = (Vec::new(), Vec::new(), 0.0);
    for ix in l.coedges() {
        let co = body.coedge(*ix).ok_or_else(|| bad("coedge"))?;
        let e = body.edge(co.edge()).ok_or_else(|| bad("edge"))?;
        edges.push(e.id().clone());
        if e.curve().is_none() && e.start() == e.end() {
            continue;
        }
        // Its last point is not counted.
        let mut c = edge_curve(body, e, work, room.saturating_add(1))?;
        if co.sense() == Sense::Reversed {
            c.points.reverse();
        }
        if c.chord_error > worst {
            worst = c.chord_error;
        }
        // The last vertex is the first of the next edge.
        c.points.pop();
        *room = room.saturating_sub(c.points.len());
        points.append(&mut c.points);
    }
    let source = Source::Loop { id: l.id().clone(), outer: l.outer(), edges };
    Ok(Curve { source, points, closed: true, chord_error: worst, left_checked: true })
}

/// Whether the material of the face is on the left of loop `at`, seen against the outward normal: the
/// chart is classified a little to each side of its longest segments. `None` if no segment decides, and
/// where the classification itself goes by the direction of the loops.
fn material_left(trim: &TrimIndex, at: usize, reversed: bool) -> Option<bool> {
    let chart = trim.chart();
    // On a doubly periodic face the even-odd rule too takes what lies far out from the direction of the loops.
    let closed = chart.period_u.is_some() || chart.period_v.is_some();
    if closed || !matches!(trim.rule(), Some(TrimRule::EvenOdd { .. })) {
        return None;
    }
    let mut segments: Vec<_> = trim.segments().iter().filter(|s| s.loop_ix == at && !s.seam).collect();
    let length = |s: &fid_geo_cad::TrimSeg| {
        let (x, y) = (s.b[0] - s.a[0], s.b[1] - s.a[1]);
        x * x + y * y
    };
    segments.sort_by(|s, t| length(t).total_cmp(&length(s)));
    for s in segments.into_iter().take(8) {
        let d = [s.b[0] - s.a[0], s.b[1] - s.a[1]];
        let m = [s.a[0] + d[0] * 0.5, s.a[1] + d[1] * 0.5];
        // From a hundredth of the segment down, until exactly one side is inside.
        for step in [1e-2, 1e-3, 1e-4] {
            let side = |f: f64| classify_uv(trim, m[0] - f * d[1], m[1] + f * d[0], 1e-12);
            match (side(step), side(-step)) {
                (Ok(TrimClass::Inside), Ok(TrimClass::Outside)) => return Some(!reversed),
                (Ok(TrimClass::Outside), Ok(TrimClass::Inside)) => return Some(reversed),
                _ => {}
            }
        }
    }
    None
}

// ---------------------------------------------------------------- mesh

/// One use of an edge: the vertices from the lower index, the triangle, and whether it runs upwards.
type Use = (u64, u64, u64, bool);

/// How many triangles or edges are done between two questions whether to give up.
const STRIDE: usize = 1 << 14;

fn mesh_edges(mesh: &Mesh, least: f64, work: &Work<'_>) -> Result<Curves, ConstructError> {
    let mut uses: Vec<Use> = Vec::new();
    for (t, [a, b, c]) in (0u64..).zip(mesh.triangles()) {
        if t % STRIDE as u64 == 0 {
            work.go_on()?;
        }
        if a == b || b == c || c == a {
            continue;
        }
        for (x, y) in [(a, b), (b, c), (c, a)] {
            uses.push(if x < y { (x, y, t, true) } else { (y, x, t, false) });
        }
    }
    uses.sort_unstable();
    let (mut undecided, mut found) = (0, 0usize);
    // For each kind the edges, each with the direction in which it is to be walked.
    let mut kinds: BTreeMap<MeshEdge, Vec<(u64, u64, bool)>> = BTreeMap::new();
    for (at, group) in uses.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)).enumerate() {
        if at % STRIDE == 0 {
            work.go_on()?;
        }
        let kind = match group {
            [_] => MeshEdge::Boundary,
            [a, b] => match angle(mesh, a, b)? {
                Some(x) if x >= least => MeshEdge::Feature,
                Some(_) => continue,
                None => {
                    undecided += 1;
                    continue;
                }
            },
            _ => MeshEdge::NonManifold,
        };
        if let Some(&(lo, hi, _, up)) = group.first() {
            kinds.entry(kind).or_default().push((lo, hi, up || kind != MeshEdge::Boundary));
            // A closed polyline has as many points as edges, an open one has one more.
            found += 1;
            if found > work.most {
                return Err(work.too_many());
            }
        }
    }
    let (mut curves, mut points_in_all) = (Vec::new(), 0usize);
    for (kind, edges) in &kinds {
        work.go_on()?;
        for (vertices, closed) in chains(edges) {
            points_in_all += vertices.len();
            if points_in_all > work.most {
                return Err(work.too_many());
            }
            let points =
                vertices.iter().map(|v| mesh.vertex(*v).ok_or_else(|| bad("mesh"))).collect::<Result<_, _>>()?;
            let source = Source::Mesh { kind: *kind, vertices };
            curves.push(Curve { source, points, closed, chord_error: 0.0, left_checked: true });
        }
    }
    Ok(Curves { curves, undecided })
}

/// The angle between the normals of the two triangles of an edge, both taken as wound the same way;
/// `None` if one has no area.
fn angle(mesh: &Mesh, a: &Use, b: &Use) -> Result<Option<f64>, ConstructError> {
    let normal = |t: u64| -> Option<V3> {
        let [i, j, k] = mesh.triangle(t)?;
        let (p, q, r) = (mesh.vertex(i)?, mesh.vertex(j)?, mesh.vertex(k)?);
        // Scaled by the longest component, so that a small triangle does not underflow.
        let (e, f) = (sub(q, p), sub(r, p));
        let s = if size(e) >= size(f) { size(e) } else { size(f) };
        let n = if s > 0.0 { cross(e.map(|x| x / s), f.map(|x| x / s)) } else { return None };
        let m = size(n);
        // A height below 1e-12 of the longest side is only rounding.
        (m > 1e-12).then(|| n.map(|x| x / m))
    };
    let (Some(n), Some(mut m)) = (normal(a.2), normal(b.2)) else { return Ok(None) };
    if a.3 == b.3 {
        m = m.map(|x| -x);
    }
    Ok(Some(fid_num::f::atan2(norm(cross(n, m))?, dot(n, m))?))
}

/// The maximal chains of a sorted list of edges, and whether each is closed (module documentation).
fn chains(edges: &[(u64, u64, bool)]) -> Vec<(Vec<u64>, bool)> {
    // Every edge at both of its ends, sorted by vertex.
    let mut ends: Vec<(u64, usize)> = Vec::with_capacity(edges.len().saturating_mul(2));
    for (k, (lo, hi, _)) in edges.iter().enumerate() {
        ends.push((*lo, k));
        ends.push((*hi, k));
    }
    ends.sort_unstable();
    let mut used = vec![false; edges.len()];
    let mut out = Vec::new();
    for (k, &(lo, hi, up)) in edges.iter().enumerate() {
        match used.get_mut(k) {
            Some(u) if !*u => *u = true,
            _ => continue,
        }
        let ahead = follow(edges, &ends, &mut used, k, hi);
        let mut chain = follow(edges, &ends, &mut used, k, lo);
        chain.reverse();
        chain.extend([lo, hi]);
        chain.extend(ahead);
        if !up {
            chain.reverse();
        }
        let closed = chain.len() > 2 && chain.first() == chain.last();
        if closed {
            chain.pop();
        }
        out.push((chain, closed));
    }
    out
}

/// The vertices after `v`, coming from edge `at`, as long as exactly two edges meet and the other one is
/// not used yet.
fn follow(edges: &[(u64, u64, bool)], ends: &[(u64, usize)], used: &mut [bool], at: usize, v: u64) -> Vec<u64> {
    let (mut chain, mut at, mut v) = (Vec::new(), at, v);
    loop {
        let from = ends.partition_point(|e| e.0 < v);
        let mut here = ends.iter().skip(from).take_while(|e| e.0 == v).map(|e| e.1);
        let next = match (here.next(), here.next(), here.next()) {
            (Some(a), Some(b), None) => {
                if a == at {
                    b
                } else {
                    a
                }
            }
            _ => return chain,
        };
        let (Some(u), Some(&(lo, hi, _))) = (used.get_mut(next), edges.get(next)) else { return chain };
        if *u {
            return chain;
        }
        *u = true;
        v = if lo == v { hi } else { lo };
        chain.push(v);
        at = next;
    }
}
