//! CAD face predicates and tangent growth (spec node `GEO.SEL.QUERY.CAD`, `REQ-001`..`REQ-005`,
//! `AC-1`..`AC-5`).
//!
//! [`CadEvaluatorImpl`] implements [`CadEvaluator`] over one GEO.CAD.TOPO.MODEL [`Body`], its
//! [`Adjacency`] (GEO.CAD.TOPO.ADJ), its [`Pcurves`] (GEO.CAD.TOPO.PCURVE, derived by the
//! caller with `fid_geo_cad::derive_pcurves`) and a caller-supplied [`CadMembership`] for groups
//! and layers. A face index in a result is the face's position in the body's canonical face
//! order, an edge index the edge's position in its canonical edge order, so results are stable
//! across re-import of the same file.
//!
//! # Targets and domains (REQ-004)
//!
//! Every predicate needs a [`GeometryElement::CadBody`] target whose body ID is the ID of the
//! body the evaluator holds. `face_ids`, `in_group`, `in_layer` and `tangent_grow` take the
//! `faces` domain only; `in_body` takes `faces` or `edges`. Any other element kind or domain
//! fails with `domain_mismatch`. A `faces` or `edges` query on an element without that domain
//! never reaches this evaluator: [`evaluate`](crate::query::eval::evaluate) itself then fails with
//! `domain_mismatch` naming the query's first CAD predicate. A CAD target that is another body
//! than the one held fails with `unresolved_reference` naming both bodies.
//!
//! # Topology IDs (REQ-001, REQ-003)
//!
//! A query's topology ID is an opaque string. It names the entity whose imported label is
//! exactly those bytes, or, when the string is a canonical lowercase hyphenated UUID, the
//! entity with that derived ID. If both readings name an entity the ID is ambiguous and
//! refused (`unresolved_reference`): a result never depends on which reading was preferred.
//! An ID that names no entity, or names an entity that is not a face, fails with
//! `unresolved_reference` naming it (escaped, never raw: C6). `face_ids` and `in_body` also
//! name a body, which must be the target's.
//!
//! # Groups and layers (REQ-001, REQ-003, REQ-005)
//!
//! [`CadMembership::group`] and [`CadMembership::layer`] return the members of an existing
//! group or layer, or [`Unresolved`] when it does not exist (`unresolved_reference` naming
//! it). Members are sorted before use, so neither the result nor the member an error names
//! depends on the order the provider returns them in. Members of other bodies are skipped
//! (a group with no member on the target gives the empty set); a body member contributes all
//! faces of the target; every face member of the target must name a face of it, whether or
//! not a body member already covers it, else `unresolved_reference`.
//!
//! # Tangent growth (REQ-002)
//!
//! The seed is evaluated through the callback ([`CadEvaluator::eval`]), must be a faces set
//! within the body, and is grown breadth first. The queue starts with the seed faces in
//! ascending face ID order; from each face, every edge of its loops in ascending edge ID order
//! is examined, the faces across the edges that pass are queued in ascending face ID order. A
//! seam edge (both coedges on one face) and a boundary edge (one coedge) lead nowhere. An edge
//! passes when its dihedral angle, the largest over [`TANGENT_SAMPLES`] samples, is at most the
//! query angle plus [`ANGLE_FLOOR_RAD`].
//!
//! **Samples.** For the edge parameter range `[t0, t1]` the samples are the midpoints of five
//! equal parameter intervals, `t_k = t0 + ((t1 - t0) * (2k + 1)) / 10` for `k = 0..4`. They
//! avoid the edge's end vertices, where a third face meets and an apex or pole can make a
//! surface normal undefined.
//!
//! **Normals.** At each sample, each coedge's trim curve gives the face parameters: an imported
//! pcurve is evaluated at the edge parameter (the same-parameter convention of
//! GEO.CAD.TOPO.PCURVE); a derived polyline is interpolated linearly in its parameters `t`
//! between the two vertices around the sample. The surface's unit normal there (GEO.NURBS
//! `Surface::normal`; the periodic coordinates of a NURBS surface are first reduced into its
//! domain) is negated for a face of sense `Reversed`, giving the outward normal of the face.
//!
//! **Angle.** The angle between the outward normals `a` and `b` is
//! `atan2(hypot(hypot(c0, c1), c2), (a0 b0 + a1 b1) + a2 b2)` with `c = a x b`, in `[0, pi]`
//! (`fid_num::f`). The design named `acos` of the clamped dot product; `acos` turns a dot
//! product one rounding below 1 into an angle of about 1.5e-8 rad, so two exactly tangent
//! faces could fail a small query angle, while the `atan2` form keeps the error at a few
//! roundings for every angle.
//!
//! **Floor.** The computed angle of exactly tangent faces is a few roundings, not zero, so the
//! comparison is `angle <= theta + ANGLE_FLOOR_RAD` with [`ANGLE_FLOOR_RAD`] = 2^-44 rad (about
//! 5.7e-14 rad, a few hundred times the rounding unit of an angle of order 1). This absolute
//! floor also covers the one rounding of `theta` itself (`theta <= pi`, so `u theta < 2^-51`).
//! A derived pcurve is only within its derivation tolerance (`tol_m`) of the edge in 3-D, so on
//! a curved face the mapped parameters, and the normal there, carry that approximation too.
//!
//! **Failures.** An edge whose angle is needed but cannot be evaluated (its coedge has no trim
//! curve, the trim curve or the surface cannot be evaluated, the normal is degenerate, or the
//! parameter range overflows) fails the whole evaluation with `invalid_predicate` naming the
//! edge and the reason: no edge is ever taken as tangent or as sharp by default. The angle
//! `theta` must be within `[0, pi]` and `tangent_grow` may be nested at most
//! [`MAX_TANGENT_NESTING`] deep (`invalid_predicate`).
//!
//! # Bounds and determinism (REQ-005)
//!
//! One evaluation visits each face at most once and evaluates each edge's angle at most once
//! (cached per edge), so work and memory are linear in the size of the body (at most
//! `MAX_ENTITIES` entities) and independent of how the query is split. Pure KNP-1 code: no
//! I/O, no `unsafe`, no panics, no hash containers, no FMA, no `f64::min`/`f64::max`, IEEE
//! total order for comparisons, transcendentals only through `fid_num::f`; class D0.

use core::cell::Cell;
use core::cmp::Ordering;
use core::fmt;
use std::collections::VecDeque;

use fid_geo_cad::{
    Adjacency, Body, CoedgeIx, Curve2, Edge, EdgeIx, EntityIx, Face, FaceIx, Label, Pcurves, Sense, SurfaceDef,
    TopologyId as CadId, TrimCurve,
};
use fid_geo_frame::AuthoredQuantity;
use fid_geo_nurbs::{Curve, NurbsSurface, Surface};
use fid_geo_types::GeometryElement;
use fid_num::f as numf;

use crate::model::{Domain, EntityId, IndexSet};
use crate::query::ast::{format_entity_id, parse_entity_id, Expr, TopologyId, MAX_QUERY_DEPTH};
use crate::query::eval::{CadEvaluator, CadPred, EvalError};

/// Samples per edge for the dihedral angle (REQ-002).
pub const TANGENT_SAMPLES: usize = 5;

/// Numerators `2k + 1` of the sample positions `(2k + 1) / 10` along the parameter range.
const SAMPLE_NUMERATORS: [f64; TANGENT_SAMPLES] = [1.0, 3.0, 5.0, 7.0, 9.0];

/// Absolute floor added to the query angle, radians: 2^-44 (see the module docs).
pub const ANGLE_FLOOR_RAD: f64 = 1.0 / 17_592_186_044_416.0;

/// Deepest nesting of `tangent_grow` seeds one evaluation accepts (the parser's depth limit).
pub const MAX_TANGENT_NESTING: usize = MAX_QUERY_DEPTH;

/// A group or layer member: a whole body (`face: None`) or one face of a body
/// (GEO.CAD.GROUP `Member`). Ordered by body, then face (`None` first).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Member {
    pub body: EntityId,
    pub face: Option<CadId>,
}

impl Member {
    /// Every face of `body`.
    pub fn whole_body(body: EntityId) -> Member {
        Member { body, face: None }
    }

    /// The face `face` of `body`.
    pub fn face(body: EntityId, face: CadId) -> Member {
        Member { body, face: Some(face) }
    }
}

/// The group or layer does not exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unresolved;

/// Group and layer membership, supplied by the caller (implemented over GEO.CAD.GROUP state by
/// GEO.SEL.QUERY.CMD). Members may come in any order and may repeat.
pub trait CadMembership {
    /// The members of group `id`, or [`Unresolved`] when there is no such group.
    fn group(&self, id: EntityId) -> Result<Vec<Member>, Unresolved>;
    /// The members of layer `id`, or [`Unresolved`] when there is no such layer.
    fn layer(&self, id: EntityId) -> Result<Vec<Member>, Unresolved>;
}

/// Why [`CadEvaluatorImpl::new`] refused its inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CadSetupError {
    /// The pcurves hold `curves` trim curves for a body of `coedges` coedges: they were derived
    /// for another body.
    PcurveCount { coedges: usize, curves: usize },
    /// The pcurves hold `charts` face charts for a body of `faces` faces.
    ChartCount { faces: usize, charts: usize },
}

impl CadSetupError {
    /// Stable machine-readable error code.
    pub fn code(&self) -> &'static str {
        match self {
            CadSetupError::PcurveCount { .. } => "pcurve_count",
            CadSetupError::ChartCount { .. } => "chart_count",
        }
    }
}

impl fmt::Display for CadSetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CadSetupError::PcurveCount { coedges, curves } => {
                write!(f, "pcurve_count: {curves} trim curves for a body of {coedges} coedges")
            }
            CadSetupError::ChartCount { faces, charts } => {
                write!(f, "chart_count: {charts} face charts for a body of {faces} faces")
            }
        }
    }
}

impl std::error::Error for CadSetupError {}

/// The two coedges of a manifold edge and the faces they lie on.
#[derive(Debug, Clone, Copy)]
struct EdgeSides {
    ca: CoedgeIx,
    fa: FaceIx,
    cb: CoedgeIx,
    fb: FaceIx,
}

/// The CAD predicate evaluator over one body (see the module docs).
pub struct CadEvaluatorImpl<'a> {
    adj: &'a Adjacency<'a>,
    pcurves: &'a Pcurves,
    members: &'a dyn CadMembership,
    nesting: Cell<usize>,
}

impl<'a> CadEvaluatorImpl<'a> {
    /// An evaluator over `adj`'s body. `pcurves` must be `derive_pcurves` of that body: one trim
    /// curve result per coedge ([`CadSetupError::PcurveCount`]) and one chart per face
    /// ([`CadSetupError::ChartCount`]).
    pub fn new(
        adj: &'a Adjacency<'a>,
        pcurves: &'a Pcurves,
        members: &'a dyn CadMembership,
    ) -> Result<CadEvaluatorImpl<'a>, CadSetupError> {
        let coedges = adj.body().coedges().len();
        let curves = pcurves.curves.len();
        if coedges != curves {
            return Err(CadSetupError::PcurveCount { coedges, curves });
        }
        let faces = adj.body().faces().len();
        let charts = pcurves.charts.len();
        if faces != charts {
            return Err(CadSetupError::ChartCount { faces, charts });
        }
        Ok(CadEvaluatorImpl { adj, pcurves, members, nesting: Cell::new(0) })
    }

    /// The body this evaluator holds.
    pub fn body(&self) -> &'a Body {
        self.adj.body()
    }

    fn check_body(&self, body: EntityId) -> Result<(), EvalError> {
        let own = *self.body().id();
        if body.to_bytes() == own {
            Ok(())
        } else {
            Err(unresolved(format!(
                "body {} does not exist on the target (its body is {})",
                format_entity_id(body),
                uuid_text(own)
            )))
        }
    }

    fn in_body(&self, body: EntityId, domain: Domain) -> Result<IndexSet, EvalError> {
        self.check_body(body)?;
        let n = match domain {
            Domain::Edges => self.body().edges().len(),
            _ => self.body().faces().len(),
        };
        if n == 0 {
            return Ok(IndexSet::empty(domain));
        }
        Ok(IndexSet::from_ranges(domain, &[(0, count(n))], count(n))?)
    }

    fn face_ids(&self, body: EntityId, ids: &[TopologyId]) -> Result<IndexSet, EvalError> {
        self.check_body(body)?;
        let mut marks = vec![false; self.body().faces().len()];
        for id in ids {
            let f = self.resolve_text(id.as_str())?;
            mark(&mut marks, f.index());
        }
        from_marks(Domain::Faces, &marks)
    }

    /// The face a query topology ID names (see the module docs).
    fn resolve_text(&self, text: &str) -> Result<FaceIx, EvalError> {
        let body = self.body();
        let imported = Label::new(text).map(CadId::Imported);
        let derived = parse_entity_id(text).map(|e| CadId::Derived(e.to_bytes()));
        let hit_imported = imported.as_ref().and_then(|id| body.lookup(id).map(|ix| (id, ix)));
        let hit_derived = derived.as_ref().and_then(|id| body.lookup(id).map(|ix| (id, ix)));
        match (hit_imported, hit_derived) {
            (Some(_), Some(_)) => Err(unresolved(format!(
                "face {text:?} is ambiguous on body {}: it is both an imported label and a derived ID",
                uuid_text(*body.id())
            ))),
            (Some((id, ix)), None) | (None, Some((id, ix))) => self.face_of(id, ix),
            (None, None) => Err(unresolved(format!("face {text:?} does not exist on body {}", uuid_text(*body.id())))),
        }
    }

    fn face_of(&self, id: &CadId, ix: EntityIx) -> Result<FaceIx, EvalError> {
        match ix {
            EntityIx::Face(f) => Ok(f),
            other => Err(unresolved(format!(
                "{id} names an entity of kind {} on body {}, not a face",
                other.kind().as_str(),
                uuid_text(*self.body().id())
            ))),
        }
    }

    fn membership(
        &self,
        what: &'static str,
        id: EntityId,
        list: Result<Vec<Member>, Unresolved>,
    ) -> Result<IndexSet, EvalError> {
        let Ok(mut members) = list else {
            return Err(unresolved(format!("{what} {} does not exist", format_entity_id(id))));
        };
        members.sort();
        let body = self.body();
        let own = EntityId::from_bytes(*body.id());
        let mut marks = vec![false; body.faces().len()];
        let mut whole = false;
        for m in members.iter().filter(|m| m.body == own) {
            let Some(face) = &m.face else {
                whole = true;
                continue;
            };
            let Some(ix) = body.lookup(face) else {
                return Err(unresolved(format!(
                    "{what} {} member face {face} does not exist on body {}",
                    format_entity_id(id),
                    uuid_text(*body.id())
                )));
            };
            let f = self.face_of(face, ix)?;
            mark(&mut marks, f.index());
        }
        if whole {
            marks.fill(true);
        }
        from_marks(Domain::Faces, &marks)
    }

    fn tangent_grow(
        &self,
        seed: &Expr,
        angle: &AuthoredQuantity,
        eval_seed: &dyn Fn(&Expr) -> Result<IndexSet, EvalError>,
    ) -> Result<IndexSet, EvalError> {
        let theta = angle.si();
        if !(0.0..=core::f64::consts::PI).contains(&theta) {
            return Err(EvalError::InvalidPredicate {
                detail: format!("tangent_grow angle {theta:e} rad is outside [0, pi]"),
            });
        }
        let depth = self.nesting.get();
        if depth >= MAX_TANGENT_NESTING {
            return Err(EvalError::InvalidPredicate {
                detail: format!("tangent_grow seeds nested deeper than {MAX_TANGENT_NESTING}"),
            });
        }
        self.nesting.set(depth + 1);
        let seeded = eval_seed(seed);
        self.nesting.set(depth);
        let seeds = seeded?;
        if seeds.domain() != Domain::Faces {
            return Err(EvalError::InvalidPredicate {
                detail: format!("tangent_grow seed is a {:?} set, not a faces set", seeds.domain()),
            });
        }
        let body = self.body();
        let faces = body.faces();
        seeds.check_bound(count(faces.len()))?;
        let limit = theta + ANGLE_FLOOR_RAD;

        // Ascending-ID rank of every face, for the visiting order.
        let mut by_id: Vec<usize> = (0..faces.len()).collect();
        by_id.sort_by_key(|&a| faces.get(a).map(Face::id));
        let mut rank = vec![0usize; faces.len()];
        for (r, &f) in by_id.iter().enumerate() {
            if let Some(slot) = rank.get_mut(f) {
                *slot = r;
            }
        }
        let by_rank = |v: &mut Vec<usize>| {
            v.sort_by_key(|&f| rank.get(f).copied().unwrap_or(usize::MAX));
            v.dedup();
        };

        let mut selected = vec![false; faces.len()];
        let mut start: Vec<usize> = seeds.iter().filter_map(|i| usize::try_from(i).ok()).collect();
        by_rank(&mut start);
        let mut queue: VecDeque<usize> = VecDeque::with_capacity(faces.len());
        for f in start {
            if mark(&mut selected, f) {
                queue.push_back(f);
            }
        }
        let mut cache: Vec<Option<f64>> = vec![None; body.edges().len()];
        while let Some(f) = queue.pop_front() {
            let face = faces.get(f).ok_or_else(|| internal("queued face out of range"))?;
            let edge_ids = self.adj.edges_of_face(face.id()).map_err(|e| internal(&e.to_string()))?;
            let mut next: Vec<usize> = Vec::new();
            for edge_id in &edge_ids {
                let Some(EntityIx::Edge(e)) = body.lookup(edge_id) else {
                    return Err(internal("an edge of a face is not an edge of the body"));
                };
                let Some(sides) = self.edge_sides(e)? else { continue };
                let other = if sides.fa.index() == f {
                    sides.fb.index()
                } else if sides.fb.index() == f {
                    sides.fa.index()
                } else {
                    return Err(internal("an edge of a face has no coedge on it"));
                };
                if selected.get(other).copied().unwrap_or(true) {
                    continue;
                }
                let slot = cache.get_mut(e.index()).ok_or_else(|| internal("edge out of range"))?;
                let worst = match *slot {
                    Some(a) => a,
                    None => {
                        let a = self.max_dihedral(e, sides.ca, sides.cb)?;
                        *slot = Some(a);
                        a
                    }
                };
                if worst.total_cmp(&limit) != Ordering::Greater {
                    next.push(other);
                }
            }
            by_rank(&mut next);
            for g in next {
                if mark(&mut selected, g) {
                    queue.push_back(g);
                }
            }
        }
        from_marks(Domain::Faces, &selected)
    }

    /// The two sides of edge `e`, or `None` for a boundary edge (one coedge) or a seam edge
    /// (both coedges on one face).
    fn edge_sides(&self, e: EdgeIx) -> Result<Option<EdgeSides>, EvalError> {
        let body = self.body();
        let edge = body.edge(e).ok_or_else(|| internal("edge out of range"))?;
        let coedges = self.adj.coedges_of_edge(edge.id()).map_err(|err| internal(&err.to_string()))?;
        match coedges.as_slice() {
            [_] => Ok(None),
            [a, b] => {
                let (ca, fa) = self.coedge_face(a)?;
                let (cb, fb) = self.coedge_face(b)?;
                Ok(if fa == fb { None } else { Some(EdgeSides { ca, fa, cb, fb }) })
            }
            other => Err(internal(&format!("edge {} has {} coedges", edge.id(), other.len()))),
        }
    }

    fn coedge_face(&self, id: &CadId) -> Result<(CoedgeIx, FaceIx), EvalError> {
        let body = self.body();
        let Some(EntityIx::Coedge(c)) = body.lookup(id) else {
            return Err(internal("a coedge of an edge is not a coedge of the body"));
        };
        let co = body.coedge(c).ok_or_else(|| internal("coedge out of range"))?;
        let lp = body.r#loop(co.r#loop()).ok_or_else(|| internal("loop out of range"))?;
        Ok((c, lp.face()))
    }

    /// The largest dihedral angle between the outward normals of the faces of coedges `ca` and
    /// `cb` over the samples of edge `e`.
    fn max_dihedral(&self, e: EdgeIx, ca: CoedgeIx, cb: CoedgeIx) -> Result<f64, EvalError> {
        let edge = self.body().edge(e).ok_or_else(|| internal("edge out of range"))?;
        let [t0, t1] = edge.param_range();
        let width = t1 - t0;
        if !width.is_finite() {
            return Err(undecidable(edge, "its parameter range width overflows".into()));
        }
        let mut worst = 0.0f64;
        for k in SAMPLE_NUMERATORS {
            let t = t0 + (width * k) / 10.0;
            let na = self.outward_normal(ca, t).map_err(|why| undecidable(edge, why))?;
            let nb = self.outward_normal(cb, t).map_err(|why| undecidable(edge, why))?;
            let a = angle_between(na, nb).map_err(|why| undecidable(edge, why))?;
            if a.total_cmp(&worst) == Ordering::Greater {
                worst = a;
            }
        }
        Ok(worst)
    }

    /// The outward unit normal of coedge `c`'s face at edge parameter `t`.
    fn outward_normal(&self, c: CoedgeIx, t: f64) -> Result<[f64; 3], String> {
        let body = self.body();
        let co = body.coedge(c).ok_or("coedge out of range")?;
        let lp = body.r#loop(co.r#loop()).ok_or("loop out of range")?;
        let face = body.face(lp.face()).ok_or("face out of range")?;
        let trim = match self.pcurves.curves.get(c.index()) {
            Some(Ok(trim)) => trim,
            Some(Err(e)) => return Err(format!("coedge {} has no trim curve ({e})", co.id())),
            None => return Err(format!("coedge {} has no trim curve entry", co.id())),
        };
        let uv = trim_uv(trim, t).map_err(|why| format!("coedge {}: {why}", co.id()))?;
        let n = surface_normal(face.surface(), uv).map_err(|why| format!("face {}: {why}", face.id()))?;
        Ok(match face.sense() {
            Sense::Same => n,
            Sense::Reversed => [-n[0], -n[1], -n[2]],
        })
    }
}

impl CadEvaluator for CadEvaluatorImpl<'_> {
    fn count(&self, domain: Domain) -> Option<u64> {
        match domain {
            Domain::Faces => Some(count(self.body().faces().len())),
            Domain::Edges => Some(count(self.body().edges().len())),
            _ => None,
        }
    }

    fn eval(
        &self,
        element: &GeometryElement,
        domain: Domain,
        pred: &CadPred<'_>,
        eval_seed: &dyn Fn(&Expr) -> Result<IndexSet, EvalError>,
    ) -> Result<IndexSet, EvalError> {
        let predicate = pred.name();
        let GeometryElement::CadBody(target) = element else {
            return Err(EvalError::DomainMismatch { predicate, domain });
        };
        let domain_ok = match pred {
            CadPred::InBody { .. } => matches!(domain, Domain::Faces | Domain::Edges),
            _ => domain == Domain::Faces,
        };
        if !domain_ok {
            return Err(EvalError::DomainMismatch { predicate, domain });
        }
        let own = *self.body().id();
        if target.body() != own {
            return Err(unresolved(format!(
                "target CAD body {} is not the body {} this evaluator holds",
                uuid_text(target.body()),
                uuid_text(own)
            )));
        }
        match *pred {
            CadPred::FaceIds { body, ids } => self.face_ids(body, ids),
            CadPred::InBody { body } => self.in_body(body, domain),
            CadPred::InGroup { group } => self.membership("group", group, self.members.group(group)),
            CadPred::InLayer { layer } => self.membership("layer", layer, self.members.layer(layer)),
            CadPred::TangentGrow { seed, angle } => self.tangent_grow(seed, angle, eval_seed),
        }
    }
}

// ---------------------------------------------------------------- helpers

fn unresolved(detail: String) -> EvalError {
    EvalError::UnresolvedReference { channel: None, index: None, detail }
}

/// A broken body invariant (unreachable for a body from `BodyBuilder::build`), still reported.
fn internal(what: &str) -> EvalError {
    EvalError::InvalidPredicate { detail: format!("tangent_grow: internal: {what}") }
}

fn undecidable(edge: &Edge, why: String) -> EvalError {
    EvalError::InvalidPredicate {
        detail: format!("tangent_grow: the dihedral angle at edge {} cannot be evaluated: {why}", edge.id()),
    }
}

fn uuid_text(b: [u8; 16]) -> String {
    format_entity_id(EntityId::from_bytes(b))
}

fn count(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

/// Marks `i`; `true` when it was not marked before (an index out of range is never marked).
fn mark(marks: &mut [bool], i: usize) -> bool {
    match marks.get_mut(i) {
        Some(m) if !*m => {
            *m = true;
            true
        }
        _ => false,
    }
}

fn from_marks(domain: Domain, marks: &[bool]) -> Result<IndexSet, EvalError> {
    let idx: Vec<u64> = marks.iter().enumerate().filter(|(_, m)| **m).map(|(i, _)| count(i)).collect();
    Ok(IndexSet::from_indices(domain, &idx, count(marks.len()))?)
}

/// Face parameters of a trim curve at edge parameter `t`.
fn trim_uv(trim: &TrimCurve, t: f64) -> Result<[f64; 2], String> {
    let uv = match trim {
        TrimCurve::Imported(p) => pcurve_at(p, t)?,
        TrimCurve::Derived { uv, t: ts, .. } => polyline_at(uv, ts, t)?,
    };
    if uv[0].is_finite() && uv[1].is_finite() {
        Ok(uv)
    } else {
        Err("its trim curve gives non-finite parameters".into())
    }
}

fn pcurve_at(p: &Curve2, t: f64) -> Result<[f64; 2], String> {
    if let Some((o, d)) = p.as_line() {
        return Ok([o[0] + t * d[0], o[1] + t * d[1]]);
    }
    match p.as_nurbs() {
        Some(n) => {
            let r = n.eval(t, 0).map_err(|e| format!("its imported pcurve cannot be evaluated ({e})"))?.p;
            Ok([r[0], r[1]])
        }
        None => Err("its imported pcurve is of an unknown kind".into()),
    }
}

/// Linear interpolation in `t` of a derived polyline whose parameters are monotone (ascending
/// for a coedge of sense `Same`, descending for `Reversed`, as GEO.CAD.TOPO.PCURVE emits them).
/// The bracketing vertices `i < j` satisfy `t_i < t < t_j` in the walking direction, so the
/// divisor is never zero; a repeated parameter (a singular vertex) is never a bracket.
fn polyline_at(uv: &[[f64; 2]], ts: &[f64], t: f64) -> Result<[f64; 2], String> {
    let (Some(&first), Some(&last)) = (ts.first(), ts.last()) else {
        return Err("its derived pcurve is empty".into());
    };
    if uv.len() != ts.len() {
        return Err("its derived pcurve has mismatched vertex and parameter counts".into());
    }
    let ascending = first.total_cmp(&last) != Ordering::Greater;
    let key = |x: f64| if ascending { x } else { -x };
    let kt = key(t);
    let j = ts.partition_point(|&x| key(x) < kt);
    let (Some(&tj), Some(&b)) = (ts.get(j), uv.get(j)) else {
        return Err(format!("parameter {t:e} lies beyond its derived pcurve"));
    };
    if key(tj).total_cmp(&kt) != Ordering::Greater {
        return Ok(b);
    }
    let i = j.checked_sub(1).ok_or_else(|| format!("parameter {t:e} lies before its derived pcurve"))?;
    let (Some(&ti), Some(&a)) = (ts.get(i), uv.get(i)) else {
        return Err("its derived pcurve is malformed".into());
    };
    let lambda = (t - ti) / (tj - ti);
    Ok([a[0] + (b[0] - a[0]) * lambda, a[1] + (b[1] - a[1]) * lambda])
}

/// Unit normal of the surface at `uv`.
fn surface_normal(def: &SurfaceDef, uv: [f64; 2]) -> Result<[f64; 3], String> {
    let r = if let Some(a) = def.as_analytic() {
        a.normal(uv[0], uv[1])
    } else if let Some(n) = def.as_nurbs() {
        let [u, v] = reduce_periodic(n, uv);
        n.normal(u, v)
    } else {
        return Err("its surface is of an unknown kind".into());
    };
    match r {
        Ok(Some(n)) => Ok(n),
        Ok(None) => Err(format!("its surface normal is degenerate at ({:e}, {:e})", uv[0], uv[1])),
        Err(e) => Err(format!("its surface cannot be evaluated at ({:e}, {:e}) ({e})", uv[0], uv[1])),
    }
}

/// A NURBS surface's periodic coordinates moved into its domain (non-periodic ones unchanged).
fn reduce_periodic(n: &NurbsSurface, uv: [f64; 2]) -> [f64; 2] {
    let ((u0, u1), (v0, v1)) = n.domain();
    [wrap(uv[0], u0, u1, n.periodic_u()), wrap(uv[1], v0, v1, n.periodic_v())]
}

/// `c` moved by whole periods `hi - lo` into `[lo, hi]` when `periodic` (a rounding that lands
/// just outside is put on the nearer end), else `c` unchanged.
fn wrap(c: f64, lo: f64, hi: f64, periodic: bool) -> f64 {
    if !periodic {
        return c;
    }
    let p = hi - lo;
    let r = c - ((c - lo) / p).floor() * p;
    if r.total_cmp(&lo) == Ordering::Less {
        lo
    } else if r.total_cmp(&hi) == Ordering::Greater {
        hi
    } else {
        r
    }
}

/// `atan2(|a x b|, a . b)`, the angle between two unit vectors in `[0, pi]`.
fn angle_between(a: [f64; 3], b: [f64; 3]) -> Result<f64, String> {
    let c = [(a[1] * b[2]) - (a[2] * b[1]), (a[2] * b[0]) - (a[0] * b[2]), (a[0] * b[1]) - (a[1] * b[0])];
    let d = ((a[0] * b[0]) + (a[1] * b[1])) + (a[2] * b[2]);
    let s = numf::hypot(c[0], c[1])
        .and_then(|h| numf::hypot(h, c[2]))
        .map_err(|e| format!("the normals' cross product cannot be measured ({e})"))?;
    numf::atan2(s, d).map_err(|e| format!("the angle between the normals cannot be evaluated ({e})"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floor_is_two_to_the_minus_44() {
        assert_eq!(ANGLE_FLOOR_RAD.to_bits(), 0x3d30_0000_0000_0000);
    }

    #[test]
    fn polyline_interpolates_both_directions() {
        let uv = [[0.0, 0.0], [1.0, 2.0], [3.0, 2.0]];
        assert_eq!(polyline_at(&uv, &[0.0, 1.0, 2.0], 0.5), Ok([0.5, 1.0]));
        assert_eq!(polyline_at(&uv, &[0.0, 1.0, 2.0], 1.0), Ok([1.0, 2.0]));
        assert_eq!(polyline_at(&uv, &[0.0, 1.0, 2.0], 0.0), Ok([0.0, 0.0]));
        assert_eq!(polyline_at(&uv, &[2.0, 1.0, 0.0], 1.5), Ok([0.5, 1.0]));
        assert_eq!(polyline_at(&uv, &[2.0, 1.0, 0.0], 0.0), Ok([3.0, 2.0]));
        // A repeated parameter (a singular vertex) is skipped, never divided by.
        let uv4 = [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [2.0, 1.0]];
        assert_eq!(polyline_at(&uv4, &[0.0, 1.0, 1.0, 2.0], 1.5), Ok([1.5, 1.0]));
    }

    #[test]
    fn polyline_refuses_outside_and_malformed() {
        let uv = [[0.0, 0.0], [1.0, 2.0]];
        assert_eq!(polyline_at(&uv, &[0.0, 1.0], 1.5), Err("parameter 1.5e0 lies beyond its derived pcurve".into()));
        assert_eq!(polyline_at(&uv, &[0.0, 1.0], -0.5), Err("parameter -5e-1 lies before its derived pcurve".into()));
        assert_eq!(polyline_at(&uv, &[], 0.5), Err("its derived pcurve is empty".into()));
        assert_eq!(
            polyline_at(&uv, &[0.0], 0.5),
            Err("its derived pcurve has mismatched vertex and parameter counts".into())
        );
    }

    #[test]
    fn angle_between_is_exact_at_zero_and_right_angles() {
        assert_eq!(angle_between([0.0, 0.0, 1.0], [0.0, 0.0, 1.0]), Ok(0.0));
        assert_eq!(angle_between([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]), numf::atan2(1.0, 0.0).map_err(|e| e.to_string()));
        assert_eq!(angle_between([0.0, 0.0, 1.0], [0.0, 0.0, -1.0]), numf::atan2(0.0, -1.0).map_err(|e| e.to_string()));
        assert!(angle_between([f64::MAX, f64::MAX, 0.0], [f64::MAX, -f64::MAX, 0.0]).is_err());
    }

    #[test]
    fn wrap_moves_periodic_coordinates_only() {
        assert_eq!(wrap(5.5, 0.0, 2.0, true), 1.5);
        assert_eq!(wrap(-0.5, 0.0, 2.0, true), 1.5);
        assert_eq!(wrap(1.0, 0.0, 2.0, true), 1.0);
        assert_eq!(wrap(-0.5, 0.0, 2.0, false), -0.5);
        assert_eq!(wrap(7.0, 1.0, 3.0, true), 1.0);
    }

    #[test]
    fn surface_normal_refuses_degenerate_and_unevaluable_points() {
        use fid_geo_cad::{Frame, SurfaceParams};
        let frame = Frame { origin: [0.0; 3], axis: [0.0, 0.0, 1.0], ref_dir: [1.0, 0.0, 0.0] };
        let apex = SurfaceDef::analytic(SurfaceParams::Cone { frame, radius: 0.0, half_angle: 0.5 })
            .map(|d| surface_normal(&d, [0.0, 0.0]));
        assert_eq!(apex, Ok(Err("its surface normal is degenerate at (0e0, 0e0)".to_string())));
        let sphere =
            SurfaceDef::analytic(SurfaceParams::Sphere { frame, radius: 1.0 }).map(|d| surface_normal(&d, [0.0, 2.0]));
        assert!(
            matches!(&sphere, Ok(Err(why)) if why.starts_with("its surface cannot be evaluated at (0e0, 2e0) (")),
            "{sphere:?}"
        );
        let plane = SurfaceDef::analytic(SurfaceParams::Plane { frame }).map(|d| surface_normal(&d, [3.0, -4.0]));
        assert_eq!(plane, Ok(Ok([0.0, 0.0, 1.0])));
    }

    #[test]
    fn mark_reports_first_marks_only() {
        let mut m = [false; 2];
        assert!(mark(&mut m, 1));
        assert!(!mark(&mut m, 1));
        assert!(!mark(&mut m, 2));
        assert_eq!(m, [false, true]);
    }
}
