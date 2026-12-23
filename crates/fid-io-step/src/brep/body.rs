//! One body from its shells: edges and vertices once per entity, loops closed by shared
//! vertices, uses paired as GEO.CAD.TOPO.MODEL wants them, then built and checked.

use std::collections::{BTreeMap, BTreeSet};

use fid_geo_cad::{
    derive_pcurves, validate, Body, BodyBuilder, Curve2, Defect, EntityIx, Sense, SurfaceDef, TopologyId,
    ValidationReport, DEFAULT_TOL_M,
};

use fid_geo_nurbs::AnalyticSurface;

use super::edge::{along, dist, hull, range, resolve, Range, Ranged};
use super::extent::{indexes, reach, Indexes};
use super::side::{look, Sides};
use super::trim::trim;
use super::{is, omission, surface, Adjustment, AdjustmentCode, BrepError, Cause, Omitted, Run, ShellIn};
use crate::geom::place::point3;
use crate::geom::read::{arg, boolean, get, reference, references};
use crate::geom::{Approx, Fail, Units};
use crate::Param;

/// An edge that lies off a face by more than the digits of a file explain, in metres.
const ASIDE_M: f64 = 1e-6;
/// A face whose surface is replaced by one further off than this, in metres, is not one to measure on: more
/// than a coordinate measuring machine tells \[unverified: a choice of this program\].
const MAX_APPROX_M: f64 = 2e-6;
/// Tracked memory of a face, a coedge and an edge.
const FACE_BYTES: u64 = 2048;
const COEDGE_BYTES: u64 = 256;

/// A body with its notes.
pub(super) struct Made {
    pub body: Body,
    pub faces: Vec<u64>,
    pub omitted: Vec<Omitted>,
    pub adjustments: Vec<Adjustment>,
    pub approximations: BTreeMap<u64, Approx>,
    pub validation: Result<ValidationReport, &'static str>,
    pub extent_m: Option<([f64; 3], [f64; 3])>,
    pub at_least_m: Option<([f64; 3], [f64; 3])>,
    pub at_most_m: Option<([f64; 3], [f64; 3])>,
    pub blind: Vec<(u64, &'static str)>,
    pub turned: BTreeSet<u64>,
    pub unsure: BTreeSet<u64>,
}

/// An edge of the file: its geometry and the vertices at the start and the end of its range.
#[derive(Clone)]
struct EdgeIn {
    /// `None` for an edge without length.
    ranged: Option<Ranged>,
    ends: [u64; 2],
}

/// A use of an edge in a loop; `along` when it runs with the edge of the body.
#[derive(Clone, Copy)]
struct Use {
    edge: Key,
    along: bool,
}

/// An `edge_curve` by number, or a side of a `poly_loop` by its two points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Curve(u64),
    Side(u64, u64),
}

impl Key {
    fn number(self) -> u64 {
        match self {
            Key::Curve(n) => n,
            Key::Side(a, _) => a,
        }
    }
}

struct LoopIn {
    entity: u64,
    uses: Vec<Use>,
}

struct FaceIn {
    entity: u64,
    /// The sense of the file's face against its surface, after the turn of its shell.
    same: bool,
    outer: Option<u64>,
    loops: Vec<LoopIn>,
    surface: SurfaceDef,
}

struct Work<'r, 'a> {
    run: &'r mut Run<'a>,
    tol: f64,
    edges: BTreeMap<Key, Result<EdgeIn, Cause>>,
    points: BTreeMap<u64, [f64; 3]>,
    /// Vertices that are one with a vertex of a lower number.
    joined: BTreeMap<u64, u64>,
    notes: Vec<Adjustment>,
    approximations: BTreeMap<u64, Approx>,
}

type Step<T> = Result<Result<T, (Cause, u64)>, BrepError>;

impl Work<'_, '_> {
    fn units(&self, n: u64) -> Result<Units, Cause> {
        match self.run.scope.units(n) {
            Some(Ok(u)) => Ok(u),
            Some(Err(r)) => Err(Cause::Units(r)),
            None => Err(Cause::Units(crate::geom::SkipReason::NoContext)),
        }
    }

    fn note(&mut self, code: AdjustmentCode, entity: u64, value: Option<f64>) {
        self.notes.push(Adjustment { code, entity, value });
    }

    /// The point of vertex `n`, or of a `cartesian_point` of a poly loop.
    fn vertex(&mut self, n: u64) -> Result<[f64; 3], Cause> {
        if let Some(&p) = self.points.get(&n) {
            return Ok(p);
        }
        let units = self.units(n)?;
        let file = self.run.file;
        let bad = Cause::Malformed;
        let inst = get(file, n).map_err(bad)?;
        let at = if is(inst, "CARTESIAN_POINT") {
            n
        } else {
            let p = match (super::of(inst, "VERTEX_POINT"), inst.parts.len()) {
                (Some(p), _) => p.last(),
                _ => None,
            };
            reference(p.ok_or(bad(Fail::Malformed { at: n, what: "vertex" }))?, n).map_err(bad)?
        };
        let p = point3(file, at, units).map_err(bad)?;
        self.points.insert(n, p);
        Ok(p)
    }

    /// The lowest vertex that `n` is one with.
    fn root(&self, n: u64) -> u64 {
        let mut at = n;
        while let Some(&up) = self.joined.get(&at) {
            at = up;
        }
        at
    }

    /// Makes `a` and `b` one vertex.
    fn join(&mut self, a: u64, b: u64) {
        let (a, b) = (self.root(a), self.root(b));
        if a == b {
            return;
        }
        let (low, high) = if a < b { (a, b) } else { (b, a) };
        let gap = match (self.points.get(&low), self.points.get(&high)) {
            (Some(&p), Some(&q)) => dist(p, q),
            _ => 0.0,
        };
        self.joined.insert(high, low);
        self.note(AdjustmentCode::VerticesJoined, high, Some(gap));
    }

    fn edge_curve(&mut self, n: u64) -> Result<EdgeIn, Cause> {
        let file = self.run.file;
        let bad = Cause::Malformed;
        let inst = get(file, n).map_err(bad)?;
        // edge_curve(name, start, end, geometry, same_sense), in parts when complex.
        let (ends, own): (&[Param], &[Param]) = match inst.parts.as_slice() {
            [(name, p)] if name.as_str() == "EDGE_CURVE" && p.len() == 5 => {
                (p.get(1..3).unwrap_or(&[]), p.get(3..).unwrap_or(&[]))
            }
            _ => match (super::of(inst, "EDGE"), super::of(inst, "EDGE_CURVE")) {
                (Some(e), Some(c)) => (e, c),
                _ => return Err(bad(Fail::Malformed { at: n, what: "edge" })),
            },
        };
        let start = reference(arg(ends, 0, n).map_err(bad)?, n).map_err(bad)?;
        let end = reference(arg(ends, 1, n).map_err(bad)?, n).map_err(bad)?;
        let geometry = reference(arg(own, 0, n).map_err(bad)?, n).map_err(bad)?;
        let same = boolean(arg(own, 1, n).map_err(bad)?, n).map_err(bad)?;
        let (p, q) = (self.vertex(start)?, self.vertex(end)?);
        let units = self.units(geometry)?;
        let shape = resolve(file, geometry, units).map_err(Cause::Geometry)?;
        Ok(match range(&shape, p, q, start == end, same, self.tol)? {
            Range::NoLength => EdgeIn { ranged: None, ends: [start, end] },
            Range::Edge(r) => {
                let ends = if r.swapped { [end, start] } else { [start, end] };
                EdgeIn { ranged: Some(*r), ends }
            }
        })
    }

    fn side(&mut self, a: u64, b: u64) -> Result<EdgeIn, Cause> {
        let (p, q) = (self.vertex(a)?, self.vertex(b)?);
        let d = crate::geom::place::sub(q, p);
        let Ok(x) = crate::geom::place::unit(d, a) else {
            return Ok(EdgeIn { ranged: None, ends: [a, b] });
        };
        let place = crate::geom::place::line_frame(p, x, a).map_err(Cause::Geometry)?;
        let shape = super::edge::EdgeShape {
            shape: super::edge::Shape::Line(fid_geo_nurbs::Line::new(place)),
            reversed: false,
        };
        Ok(match range(&shape, p, q, false, true, self.tol)? {
            Range::Edge(r) => EdgeIn { ranged: Some(*r), ends: [a, b] },
            Range::NoLength => EdgeIn { ranged: None, ends: [a, b] },
        })
    }

    /// The edge of a key, read once.
    fn edge(&mut self, key: Key) -> Result<EdgeIn, Cause> {
        if let Some(e) = self.edges.get(&key) {
            return e.clone();
        }
        let made = match key {
            Key::Curve(n) => self.edge_curve(n),
            Key::Side(a, b) => self.side(a, b),
        };
        self.edges.insert(key, made.clone());
        made
    }

    /// The uses of a loop in the direction of the file, or `None` for a loop that is a point.
    fn loop_uses(&mut self, n: u64) -> Step<Option<Vec<Use>>> {
        let file = self.run.file;
        let bad = |f| Ok(Err((Cause::Malformed(f), n)));
        let inst = match get(file, n) {
            Ok(i) => i,
            Err(e) => return bad(e),
        };
        if is(inst, "VERTEX_LOOP") {
            return Ok(Ok(None));
        }
        let poly = is(inst, "POLY_LOOP");
        let items = super::last(inst, if poly { "POLY_LOOP" } else { "EDGE_LOOP" })
            .or_else(|| super::last(inst, "PATH"))
            .ok_or(Fail::Malformed { at: n, what: "loop" })
            .and_then(|p| references(p, n));
        let items = match items {
            Ok(i) => i,
            Err(e) => return bad(e),
        };
        self.run.coedges = self.run.coedges.saturating_add(items.len() as u64);
        if self.run.coedges > self.run.opts.max_coedges {
            return Err(BrepError::TooMany { name: "edge uses", limit: self.run.opts.max_coedges });
        }
        let mut uses = Vec::new();
        for (k, &item) in items.iter().enumerate() {
            self.run.step(item, COEDGE_BYTES)?;
            if poly {
                let next = items.get((k + 1) % items.len()).copied().unwrap_or(item);
                if next == item {
                    continue;
                }
                let (a, b) = if item < next { (item, next) } else { (next, item) };
                let key = Key::Side(a, b);
                if let Err(c) = self.edge(key) {
                    return Ok(Err((c, item)));
                }
                uses.push(Use { edge: key, along: item == a });
                continue;
            }
            // oriented_edge(name, *, *, edge, orientation).
            let read = get(file, item).and_then(|o| {
                if is(o, "EDGE_CURVE") {
                    return Ok((item, true));
                }
                let p = super::of(o, "ORIENTED_EDGE").ok_or(Fail::Malformed { at: item, what: "oriented_edge" })?;
                let count = p.len();
                let edge = reference(arg(p, count.wrapping_sub(2), item)?, item)?;
                Ok((edge, boolean(arg(p, count.wrapping_sub(1), item)?, item)?))
            });
            let (edge, forward) = match read {
                Ok(r) => r,
                Err(e) => return bad(e),
            };
            let key = Key::Curve(edge);
            match self.edge(key) {
                Ok(e) => {
                    let swapped = e.ranged.as_ref().is_some_and(|r| r.swapped);
                    uses.push(Use { edge: key, along: forward != swapped });
                }
                Err(c) => return Ok(Err((c, edge))),
            }
        }
        if uses.is_empty() {
            return bad(Fail::Malformed { at: n, what: "empty_loop" });
        }
        Ok(Ok(Some(uses)))
    }

    /// The vertices at the start and the end of a use.
    fn ends(&self, u: Use) -> Option<[u64; 2]> {
        let Some(Ok(e)) = self.edges.get(&u.edge) else { return None };
        Some(if u.along { e.ends } else { [e.ends[1], e.ends[0]] })
    }

    /// Joins the vertices that neighbours in the loop share a point with; false when two are
    /// apart.
    fn close(&mut self, uses: &[Use]) -> bool {
        let mut pairs = Vec::with_capacity(uses.len());
        for (k, &u) in uses.iter().enumerate() {
            let next = uses.get((k + 1) % uses.len()).copied().unwrap_or(u);
            let (Some([_, end]), Some([start, _])) = (self.ends(u), self.ends(next)) else { return false };
            if self.root(end) == self.root(start) {
                continue;
            }
            let (Some(&p), Some(&q)) = (self.points.get(&end), self.points.get(&start)) else { return false };
            if dist(p, q) > self.tol {
                return false;
            }
            pairs.push((end, start));
        }
        for (a, b) in pairs {
            self.join(a, b);
        }
        true
    }

    /// One face; `turned` when its shell uses it the other way round.
    fn face(&mut self, n: u64, turned: bool, backwards: bool) -> Step<FaceIn> {
        let file = self.run.file;
        let bad = |f: Fail| Ok(Err((Cause::Malformed(f), n)));
        self.run.faces = self.run.faces.saturating_add(1);
        if self.run.faces > self.run.opts.max_faces {
            return Err(BrepError::TooMany { name: "faces", limit: self.run.opts.max_faces });
        }
        self.run.step(n, FACE_BYTES)?;
        // advanced_face(name, bounds, surface, same_sense), in parts when complex.
        let read = get(file, n).and_then(|inst| {
            let (bounds, own): (&Param, &[Param]) = match inst.parts.as_slice() {
                [(name, p)] if matches!(name.as_str(), "ADVANCED_FACE" | "FACE_SURFACE") => {
                    (arg(p, 1, n)?, p.get(2..).unwrap_or(&[]))
                }
                _ => {
                    let face = super::of(inst, "FACE").ok_or(Fail::Malformed { at: n, what: "face" })?;
                    (arg(face, 0, n)?, super::of(inst, "FACE_SURFACE").unwrap_or(&[]))
                }
            };
            Ok((references(bounds, n)?, reference(arg(own, 0, n)?, n)?, boolean(arg(own, 1, n)?, n)?))
        });
        let (bounds, surface_n, same_sense) = match read {
            Ok(r) => r,
            Err(e) => return bad(e),
        };
        let mut loops: Vec<LoopIn> = Vec::new();
        let mut outer: Vec<u64> = Vec::new();
        let mut points: Vec<[f64; 3]> = Vec::new();
        for b in bounds {
            let read = get(file, b).and_then(|inst| {
                let own = super::of(inst, "FACE_BOUND").or_else(|| super::of(inst, "FACE_OUTER_BOUND"));
                let p = own.filter(|p| p.len() >= 2).ok_or(Fail::Malformed { at: b, what: "face_bound" })?;
                let count = p.len();
                let l = reference(arg(p, count.wrapping_sub(2), b)?, b)?;
                Ok((l, boolean(arg(p, count.wrapping_sub(1), b)?, b)?, is(inst, "FACE_OUTER_BOUND")))
            });
            let (l, orientation, is_outer) = match read {
                Ok(r) => r,
                Err(e) => return bad(e),
            };
            let mut uses = match self.loop_uses(l)? {
                Ok(Some(u)) => u,
                Ok(None) => {
                    self.note(AdjustmentCode::VertexLoopLeftOut, l, None);
                    continue;
                }
                Err(e) => return Ok(Err(e)),
            };
            if (orientation == turned) != backwards {
                uses.reverse();
                uses.iter_mut().for_each(|u| u.along = !u.along);
            }
            if !self.close(&uses) {
                return Ok(Err((Cause::LoopOpen, l)));
            }
            for &u in &uses {
                if let Some(Ok(EdgeIn { ranged: Some(r), .. })) = self.edges.get(&u.edge) {
                    hull(&r.curve, r.range, &mut points);
                }
            }
            if is_outer {
                outer.push(l);
            }
            // Edges without length hold the loop together but are no edges of a body.
            let mut kept = Vec::with_capacity(uses.len());
            for u in uses {
                match self.edges.get(&u.edge) {
                    Some(Ok(EdgeIn { ranged: Some(_), .. })) => kept.push(u),
                    Some(Ok(EdgeIn { ends: [a, b], .. })) => {
                        let (a, b) = (*a, *b);
                        self.join(a, b);
                        self.note(AdjustmentCode::EdgeWithoutLength, u.edge.number(), None);
                    }
                    _ => return bad(Fail::Malformed { at: l, what: "edge" }),
                }
            }
            if kept.is_empty() {
                self.note(AdjustmentCode::VertexLoopLeftOut, l, None);
            } else {
                loops.push(LoopIn { entity: l, uses: kept });
            }
        }
        let units = match self.units(surface_n) {
            Ok(u) => u,
            Err(c) => return Ok(Err((c, surface_n))),
        };
        let opts = &self.run.opts.geometry;
        let edges = &self.edges;
        let bound = || {
            let uses = loops.iter().flat_map(|l| &l.uses);
            let ranged = uses.filter_map(|u| match edges.get(&u.edge) {
                Some(Ok(EdgeIn { ranged: Some(r), .. })) => Some(r),
                _ => None,
            });
            ranged.flat_map(|r| along(&r.curve, r.range)).collect()
        };
        let surf = surface::surface(file, surface_n, units, &points, &bound, opts, &mut self.run.warnings);
        let made = surf.and_then(|r| {
            let (flipped, approx) = (r.flipped, r.approx);
            Ok((r.definition(surface_n)?, flipped, approx))
        });
        let (surface, flipped, approx) = match made {
            Ok(m) => m,
            Err(e) => return Ok(Err((Cause::Geometry(e), surface_n))),
        };
        if let Some(a) = approx {
            self.approximations.insert(n, a);
        }
        if outer.len() > 1 {
            self.note(AdjustmentCode::SeveralOuterBounds, n, Some(outer.len() as f64));
            outer.clear();
        }
        let same = (same_sense != flipped) != turned;
        Ok(Ok(FaceIn { entity: n, same, outer: outer.first().copied(), loops, surface }))
    }
}

/// One edge of the body: which shell uses it and in which directions.
struct Copy {
    index: usize,
    shell: usize,
    along: bool,
    against: bool,
}

/// The coedge that trims at a tolerance of its own.
type Trims = BTreeMap<usize, Curve2>;

/// The description of a body as the builder of GEO wants it.
struct Plan {
    shells: Vec<(u64, bool, Vec<FaceIn>)>,
}

fn label(n: u64) -> String {
    format!("#{n}")
}

impl Plan {
    /// The builder with everything in canonical order, so that builder and body indexes agree.
    fn builder(&self, id: [u8; 16], work: &Work<'_, '_>, trims: &Trims, notes: &mut Vec<Adjustment>) -> BodyBuilder {
        let mut b = BodyBuilder::new(id);
        let mut vertices: BTreeMap<u64, usize> = BTreeMap::new();
        let mut copies: BTreeMap<Key, Vec<Copy>> = BTreeMap::new();
        let mut taken: BTreeSet<u64> = BTreeSet::new();
        let mut coedge = 0usize;
        let mut shells: Vec<Vec<usize>> = Vec::new();
        for (s, (_, _, faces)) in self.shells.iter().enumerate() {
            let mut made_faces = Vec::with_capacity(faces.len());
            for f in faces {
                let mut loops = Vec::with_capacity(f.loops.len());
                for l in &f.loops {
                    let mut coedges = Vec::with_capacity(l.uses.len());
                    for u in &l.uses {
                        let Some(Ok(EdgeIn { ranged: Some(r), ends })) = work.edges.get(&u.edge) else { continue };
                        let list = copies.entry(u.edge).or_default();
                        let free =
                            list.iter_mut().find(|c| c.shell == s && !(if u.along { c.along } else { c.against }));
                        let index = match free {
                            Some(c) => {
                                c.along |= u.along;
                                c.against |= !u.along;
                                c.index
                            }
                            None => {
                                let n = u.edge.number();
                                if let Some(first) = list.first() {
                                    let code = if list.iter().any(|c| c.shell == s) || first.shell == s {
                                        AdjustmentCode::EdgeSharedByMany
                                    } else {
                                        AdjustmentCode::EdgeSharedByShells
                                    };
                                    notes.push(Adjustment { code, entity: n, value: None });
                                }
                                let mut at = |v: u64| {
                                    let v = work.root(v);
                                    let p = work.points.get(&v).copied().unwrap_or([f64::NAN; 3]);
                                    *vertices.entry(v).or_insert_with(|| b.add_vertex(p, Some(&label(v))))
                                };
                                let (from, to) = (at(ends[0]), at(ends[1]));
                                let name = match u.edge {
                                    Key::Curve(_) if list.is_empty() => Some(label(n)),
                                    _ => None,
                                };
                                let index = b.add_edge(Some(r.curve.clone()), from, to, r.range, name.as_deref());
                                list.push(Copy { index, shell: s, along: u.along, against: !u.along });
                                index
                            }
                        };
                        let sense = if u.along { Sense::Same } else { Sense::Reversed };
                        coedges.push(b.add_coedge(index, sense, trims.get(&coedge).cloned(), None));
                        coedge += 1;
                    }
                    let mut name = |n: u64| {
                        if taken.insert(n) {
                            Some(label(n))
                        } else {
                            notes.push(Adjustment { code: AdjustmentCode::EntityUsedTwice, entity: n, value: None });
                            None
                        }
                    };
                    let name = name(l.entity);
                    loops.push(b.add_loop(coedges, f.outer == Some(l.entity), name.as_deref()));
                }
                let name = if taken.insert(f.entity) {
                    Some(label(f.entity))
                } else {
                    notes.push(Adjustment { code: AdjustmentCode::EntityUsedTwice, entity: f.entity, value: None });
                    None
                };
                let sense = if f.same { Sense::Same } else { Sense::Reversed };
                made_faces.push(b.add_face(f.surface.clone(), sense, loops, name.as_deref()));
            }
            shells.push(made_faces);
        }
        for (s, ((entity, closed, _), faces)) in self.shells.iter().zip(shells).enumerate() {
            let open = copies.values().flatten().filter(|c| c.shell == s && !(c.along && c.against)).count();
            if *closed && open > 0 {
                notes.push(Adjustment {
                    code: AdjustmentCode::ShellNotClosed,
                    entity: *entity,
                    value: Some(open as f64),
                });
            }
            b.add_shell(faces, *closed && open == 0);
        }
        b
    }
}

impl Plan {
    fn backwards(&self) -> BTreeSet<u64> {
        self.shells.iter().filter(|s| s.1).flat_map(|s| against_others(&s.2)).collect()
    }

    /// The faces of closed shells that run along an edge in the same direction as the face on its other
    /// side, so that one of the two shows its inside: of each connected part of a shell the smaller group.
    fn faces_against(&self) -> BTreeSet<u64> {
        let mut out = BTreeSet::new();
        for (_, closed, faces) in &self.shells {
            if !closed {
                continue;
            }
            let mut uses: BTreeMap<Key, Vec<(usize, bool)>> = BTreeMap::new();
            for (k, f) in faces.iter().enumerate() {
                f.loops.iter().flat_map(|l| &l.uses).for_each(|u| uses.entry(u.edge).or_default().push((k, u.along)));
            }
            let mut beside: Vec<Vec<(usize, bool)>> = vec![Vec::new(); faces.len()];
            for list in uses.values() {
                let [(a, x), (b, y)] = list[..] else { continue };
                if a != b {
                    for (from, to) in [(a, b), (b, a)] {
                        if let Some(l) = beside.get_mut(from) {
                            l.push((to, x == y));
                        }
                    }
                }
            }
            let mut group: Vec<Option<bool>> = vec![None; faces.len()];
            for first in 0..faces.len() {
                if group.get(first).copied().flatten().is_some() {
                    continue;
                }
                let (mut stack, mut sides) = (vec![(first, false)], [Vec::new(), Vec::new()]);
                while let Some((k, side)) = stack.pop() {
                    let Some(slot @ None) = group.get_mut(k) else { continue };
                    *slot = Some(side);
                    if let (Some(f), Some(s)) = (faces.get(k), sides.get_mut(usize::from(side))) {
                        s.push(f.entity);
                    }
                    stack.extend(beside.get(k).into_iter().flatten().map(|&(to, against)| (to, side != against)));
                }
                let [a, b] = sides;
                out.extend(if b.len() <= a.len() { b } else { a });
            }
        }
        out
    }
}

/// The faces on spheres and tori whose bounds have to run the other way round to agree with all their
/// neighbours in the shell; none where two neighbours ask for different things, or where no face on
/// another surface is connected.
fn against_others(faces: &[FaceIn]) -> BTreeSet<u64> {
    let mut out = BTreeSet::new();
    // The edges between two faces: whether both use them in the same direction.
    let mut uses: BTreeMap<Key, Vec<(usize, bool)>> = BTreeMap::new();
    for (i, f) in faces.iter().enumerate() {
        for u in f.loops.iter().flat_map(|l| &l.uses) {
            uses.entry(u.edge).or_default().push((i, u.along));
        }
    }
    let mut next: Vec<Vec<(usize, bool)>> = vec![Vec::new(); faces.len()];
    let mut wrong = false;
    for list in uses.values() {
        let [(a, x), (b, y)] = list.as_slice() else { continue };
        if a == b {
            continue;
        }
        wrong |= x == y;
        for (from, to) in [(*a, *b), (*b, *a)] {
            if let Some(n) = next.get_mut(from) {
                n.push((to, x == y));
            }
        }
    }
    if !wrong {
        return out;
    }
    let free: Vec<bool> = faces
        .iter()
        .map(|f| matches!(f.surface.as_analytic(), Some(AnalyticSurface::Sphere(_) | AnalyticSurface::Torus(_))))
        .collect();
    let is_free = |i: usize| free.get(i) == Some(&true);
    let mut seen = vec![false; faces.len()];
    for start in 0..faces.len() {
        if !is_free(start) || seen.get(start) != Some(&false) {
            continue;
        }
        // The spheres and tori that hang together, each with the way it has to run relative to the
        // first one, and what their other neighbours ask of the first one.
        let mut ways: BTreeMap<usize, bool> = BTreeMap::from([(start, false)]);
        let mut open = vec![start];
        let mut asked: Option<bool> = None;
        let mut agree = true;
        while let Some(i) = open.pop() {
            if let Some(s) = seen.get_mut(i) {
                *s = true;
            }
            let way = ways.get(&i).copied().unwrap_or(false);
            for &(j, same) in next.get(i).into_iter().flatten() {
                if is_free(j) {
                    match ways.get(&j) {
                        Some(&w) => agree &= w == (way != same),
                        None => {
                            ways.insert(j, way != same);
                            open.push(j);
                        }
                    }
                } else {
                    let first = way != same;
                    agree &= asked.map_or(true, |a| a == first);
                    asked = Some(first);
                }
            }
        }
        let (Some(first), true) = (asked, agree) else { continue };
        out.extend(ways.iter().filter(|(_, &way)| way != first).filter_map(|(&i, _)| faces.get(i)).map(|f| f.entity));
    }
    out
}

/// The coedges of the plan with their surface, in canonical order.
fn coedges(plan: &Plan) -> impl Iterator<Item = (&SurfaceDef, Use)> {
    plan.shells
        .iter()
        .flat_map(|s| s.2.iter())
        .flat_map(|f| f.loops.iter().flat_map(|l| l.uses.iter()).map(|&u| (&f.surface, u)))
}

/// Trimming curves for the coedges `which` names. An edge lies on two faces, and on a seam twice
/// on one, so each pair of edge and face is trimmed once.
fn trims(
    work: &mut Work<'_, '_>,
    plan: &Plan,
    which: impl Fn(usize, &SurfaceDef) -> bool,
    out: &mut Trims,
) -> Result<(), BrepError> {
    let mut last: Option<(*const SurfaceDef, BTreeMap<Key, Option<Curve2>>)> = None;
    for (i, (surface, u)) in coedges(plan).enumerate() {
        if !which(i, surface) {
            continue;
        }
        let face: *const SurfaceDef = surface;
        if last.as_ref().map_or(true, |l| l.0 != face) {
            last = Some((face, BTreeMap::new()));
        }
        let Some((_, done)) = last.as_mut() else { continue };
        if let Some(c) = done.get(&u.edge) {
            if let Some(c) = c {
                out.insert(i, c.clone());
            }
            continue;
        }
        let Some(Ok(EdgeIn { ranged: Some(r), .. })) = work.edges.get(&u.edge) else { continue };
        let made = trim(surface, &r.curve, r.range);
        let n = u.edge.number();
        if let Some((_, dev)) = &made {
            if *dev > DEFAULT_TOL_M {
                work.notes.push(Adjustment { code: AdjustmentCode::TrimmedAtTolerance, entity: n, value: Some(*dev) });
            }
        }
        let curve = made.map(|m| m.0);
        if let Some(c) = &curve {
            out.insert(i, c.clone());
        }
        done.insert(u.edge, curve);
        let size = curve_bytes(out.get(&i));
        work.run.step(n, size)?;
    }
    Ok(())
}

fn curve_bytes(c: Option<&Curve2>) -> u64 {
    c.and_then(Curve2::as_nurbs).map_or(0, |n| 64 * n.ctrl().len() as u64)
}

/// What becomes a body.
pub(super) struct Source<'s> {
    /// The solid, model or shell.
    pub entity: u64,
    pub shells: &'s [ShellIn],
    /// Faces whose bounds run the other way round than the file says.
    pub bounds: &'s BTreeSet<u64>,
    /// All shells after the first one are around voids.
    pub solid: bool,
    pub tol: f64,
    pub id: [u8; 16],
}

/// Builds one body. `Err` holds the omissions when no face is left.
///
/// A closed shell that shows its inside as a whole is turned round: what is outside of a closed surface
/// does not depend on its flags. That holds as long as the flags do not say which part of a ball a face is: one
/// wrong flag there makes a sound body into another that is inside out.
pub(super) fn build(
    run: &mut Run<'_>,
    source: &Source<'_>,
    omitted: &[Omitted],
    seen: &mut BTreeSet<u64>,
) -> Result<Result<Made, Vec<Omitted>>, BrepError> {
    let Built { mut made, inside_out, open, backwards, proven } = match build_once(run, source, omitted.to_vec(), seen)?
    {
        Ok(m) => m,
        Err(left) => return Ok(Err(left)),
    };
    if !run.opts.turn {
        return Ok(Ok(made));
    }
    if !backwards.is_empty() && backwards.is_subset(&proven) {
        if let Some(made) = bounds_turned(run, source, omitted, seen, &backwards)? {
            return Ok(Ok(made));
        }
    }
    if inside_out.is_empty() || !made.turned.is_empty() {
        // Some faces are turned and the rest shows its inside: what is right cannot be told.
        made.turned.extend(
            source.shells.iter().filter(|s| inside_out.contains(&s.entity)).flat_map(|s| s.faces.iter().map(|f| f.0)),
        );
        return Ok(Ok(made));
    }
    let turned = source.shells.iter().filter(|s| inside_out.contains(&s.entity));
    let doubted: Vec<u64> = turned.flat_map(|s| s.faces.iter().map(|f| f.0)).filter(|f| open.contains(f)).collect();
    if !doubted.is_empty() {
        made.unsure.extend(doubted);
        return Ok(Ok(made));
    }
    let mut shells = source.shells.to_vec();
    for s in shells.iter_mut().filter(|s| inside_out.contains(&s.entity)) {
        s.faces.iter_mut().for_each(|f| f.1 = !f.1);
    }
    let again = Source { shells: &shells, ..*source };
    let Built { mut made, inside_out: left, .. } = match build_once(run, &again, omitted.to_vec(), seen)? {
        Ok(m) => m,
        Err(left) => return Ok(Err(left)),
    };
    for s in &shells {
        if left.contains(&s.entity) {
            made.turned.extend(s.faces.iter().map(|f| f.0));
        } else if inside_out.contains(&s.entity) {
            let faces = Some(s.faces.len() as f64);
            made.adjustments.push(Adjustment { code: AdjustmentCode::ShellTurned, entity: s.entity, value: faces });
        }
    }
    made.adjustments.sort_by_key(|a| (a.code, a.entity));
    Ok(Ok(made))
}

/// The body with the bounds of the faces `backwards` run the other way round (REQ-014), when that makes a
/// sound solid.
///
/// Faces on balls and rings that run against their neighbours have wrong bounds, or a wrong sense and wrong
/// bounds, or the neighbours have. Only in the first case do they name the wrong part of their surface, so
/// that has to be proven of each of them by itself, before this is called.
fn bounds_turned(
    run: &mut Run<'_>,
    source: &Source<'_>,
    omitted: &[Omitted],
    seen: &mut BTreeSet<u64>,
    backwards: &BTreeSet<u64>,
) -> Result<Option<Made>, BrepError> {
    let whole = |b: &Built| {
        let shells = b.made.body.shells();
        shells.len() == source.shells.len()
            && shells.iter().zip(source.shells).all(|(is, was)| is.closed() || !was.closed)
            && !b.made.adjustments.iter().any(|a| a.code == AdjustmentCode::ShellNotClosed)
    };
    let sound = |b: &Built| {
        let against = |d: &Defect| matches!(d, Defect::InconsistentOrientation { .. });
        whole(b)
            && b.inside_out.is_empty()
            && b.made.turned.is_empty()
            && b.made.unsure.is_empty()
            && !b.made.adjustments.iter().any(|a| a.code == AdjustmentCode::SideUnknown)
            && b.made.validation.as_ref().is_ok_and(|v| !v.defects.iter().any(against))
    };
    let bounds: BTreeSet<u64> = source.bounds.symmetric_difference(backwards).copied().collect();
    let Ok(one) = build_once(run, &Source { bounds: &bounds, ..*source }, omitted.to_vec(), seen)? else {
        return Ok(None);
    };
    if !sound(&one) {
        return Ok(None);
    }
    let mut made = one.made;
    let note = |&entity| Adjustment { code: AdjustmentCode::BoundsTurned, entity, value: None };
    made.adjustments.extend(backwards.iter().map(note));
    made.adjustments.sort_by_key(|a| (a.code, a.entity));
    Ok(Some(made))
}

/// Faces whose bounds cross once their edges, which lie off them, are trimmed where they lie: a slot that is
/// narrower than its edges are aside. What is left between such bounds is another face.
fn crossed(
    body: &Body,
    validation: &Result<ValidationReport, &'static str>,
    notes: &[Adjustment],
) -> Vec<(u64, &'static str)> {
    let aside = |a: &&Adjustment| a.code == AdjustmentCode::TrimmedAtTolerance && a.value.is_some_and(|v| v > ASIDE_M);
    let aside: BTreeSet<String> = notes.iter().filter(aside).map(|a| format!("#{}", a.entity)).collect();
    let mut out = Vec::new();
    for d in validation.iter().flat_map(|v| &v.defects) {
        let Defect::SelfIntersectingLoop { r#loop } = d else { continue };
        let Some(EntityIx::Loop(l)) = body.lookup(r#loop) else { continue };
        let Some(face) = body.r#loop(l).and_then(|l| body.face(l.face())) else { continue };
        let edges = face.loops().iter().filter_map(|&l| body.r#loop(l)).flat_map(|l| l.coedges());
        let mut edges = edges.filter_map(|&c| body.edge(body.coedge(c)?.edge()));
        if edges.any(|e| imported(e.id()).is_some_and(|n| aside.contains(n))) {
            out.extend(imported(face.id()).and_then(|n| Some((n.strip_prefix('#')?.parse().ok()?, "bounds_cross"))));
        }
    }
    out
}

fn imported(id: &TopologyId) -> Option<&str> {
    match id {
        TopologyId::Imported(label) => Some(label.as_str()),
        _ => None,
    }
}

/// A body and what is known of its sides.
struct Built {
    made: Made,
    /// Closed shells that show their inside.
    inside_out: BTreeSet<u64>,
    open: BTreeSet<u64>,
    /// Faces on balls and rings that run against their neighbours, see [`Plan::backwards`].
    backwards: BTreeSet<u64>,
    /// Faces of which the file names a part of the surface that they cannot be, whatever the flags of others say.
    proven: BTreeSet<u64>,
}

/// Builds one body and says which of its closed shells show their inside.
fn build_once(
    run: &mut Run<'_>,
    source: &Source<'_>,
    mut omitted: Vec<Omitted>,
    seen: &mut BTreeSet<u64>,
) -> Result<Result<Built, Vec<Omitted>>, BrepError> {
    let Source { entity, shells, bounds, solid, tol, id } = *source;
    let mut work = Work {
        run,
        tol,
        edges: BTreeMap::new(),
        points: BTreeMap::new(),
        joined: BTreeMap::new(),
        notes: Vec::new(),
        approximations: BTreeMap::new(),
    };
    let mut plan = Plan { shells: Vec::new() };
    for s in shells {
        let mut faces = Vec::new();
        for &(n, turned) in &s.faces {
            match work.face(n, turned, bounds.contains(&n))? {
                Ok(f) => faces.push(f),
                Err((cause, near)) => omitted.push(omission(work.run.file, n, cause, near)),
            }
        }
        if !faces.is_empty() {
            plan.shells.push((s.entity, s.closed, faces));
        }
    }
    if plan.shells.is_empty() {
        return Ok(Err(omitted));
    }
    seen.extend(work.edges.keys().map(|k| k.number()));
    let mut from_plan = Vec::new();
    let mut cut = Trims::new();
    trims(&mut work, &plan, |_, s| s.as_nurbs().is_some(), &mut cut)?;
    let built = plan.builder(id, &work, &cut, &mut from_plan).build();
    let mut body = match built {
        Ok(b) => b,
        Err(e) => {
            // Every rule of the builder is met above, so this is a fault of this module; the body
            // is named as missing and not dropped.
            let entity = shells.first().map_or(0, |s| s.entity);
            let mut o = omission(work.run.file, entity, Cause::GeometryInvalid, entity);
            o.detail = e.code();
            omitted.push(o);
            return Ok(Err(omitted));
        }
    };
    let opts = work.run.opts.clone();
    let check =
        |body: &Body| if opts.check { validate(body, tol, None).map_err(|e| e.code()) } else { Err("not_checked") };
    // A comparison trims within its own tolerance, which is closer than that of the file.
    let mut pcurves = derive_pcurves(&body, DEFAULT_TOL_M);
    work.run.step(entity, 0)?;
    // What is not trimmed by that: an apex or a pole that the digits of the file put a little aside, or an
    // edge off its surface.
    let mut failed: BTreeSet<usize> =
        pcurves.iter().flat_map(|p| p.curves.iter().enumerate()).filter(|(_, c)| c.is_err()).map(|(i, _)| i).collect();
    let mut validation = Err("not_checked");
    for _ in 0..2 {
        if !failed.is_empty() {
            let before = cut.len();
            trims(&mut work, &plan, |i, _| failed.contains(&i), &mut cut)?;
            if cut.len() > before {
                if let Ok(b) = plan.builder(id, &work, &cut, &mut Vec::new()).build() {
                    body = b;
                    pcurves = derive_pcurves(&body, DEFAULT_TOL_M);
                }
            }
        }
        validation = check(&body);
        // What fails only within the tolerance of the file.
        let more = validation.iter().flat_map(|v| v.defects.iter()).filter_map(|d| match d {
            Defect::PcurveFailed { coedge, .. } => match body.lookup(coedge) {
                Some(EntityIx::Coedge(c)) => Some(c.index()),
                _ => None,
            },
            _ => None,
        });
        failed = more.filter(|c| !failed.contains(c)).collect();
        if failed.is_empty() {
            break;
        }
    }
    let mut sides = Sides::default();
    let (mut extent_m, mut at_least_m, mut at_most_m) = (None, None, None);
    if let Ok(pcurves) = &pcurves {
        let indexes = if opts.check { indexes(&body, pcurves) } else { Indexes::new() };
        if let Some((known, at_most)) = reach(&body, &indexes) {
            if opts.check {
                let first = shells.first().map(|s| s.entity) == plan.shells.first().map(|s| s.0);
                let outer = if solid { usize::from(first) } else { plan.shells.len() };
                let trimmed = work.notes.iter().filter(|a| a.code == AdjustmentCode::TrimmedAtTolerance);
                let off = trimmed.filter_map(|a| a.value).fold(0.0, |m, v| if v > m { v } else { m });
                sides = look(work.run, &body, pcurves, at_most, outer, entity, indexes, off)?;
                extent_m = (known == at_most).then_some(known);
            }
            at_least_m = Some(known);
            at_most_m = Some(at_most);
        }
    }
    let shell_at = |place: &usize| plan.shells.get(*place).map(|s| s.0);
    let mut turned = plan.faces_against();
    turned.append(&mut sides.turned);
    if turned.is_empty() && sides.unsure.is_empty() {
        turned.append(&mut sides.shown);
    }
    if turned.is_empty() {
        for s in sides.unseen.iter().filter_map(shell_at).chain(sides.half.iter().copied()) {
            work.note(AdjustmentCode::SideUnknown, s, None);
        }
    }
    let inside_out = sides.inside_out.iter().filter_map(shell_at).collect();
    let mut notes = std::mem::take(&mut work.notes);
    notes.append(&mut from_plan);
    let faces = plan.shells.iter().flat_map(|s| s.2.iter()).map(|f| f.entity).collect();
    omitted.sort_by_key(|o| o.entity);
    notes.sort_by_key(|a| (a.code, a.entity));
    notes.dedup();
    let approximations = work.approximations;
    let mut blind = sides.blind;
    // Not finite is too far as well.
    let near = |a: &Approx| a.max_dev_m <= MAX_APPROX_M;
    blind.extend(approximations.iter().filter(|(_, a)| !near(a)).map(|(&n, _)| (n, "approximated_too_far")));
    blind.extend(crossed(&body, &validation, &notes));
    blind.sort_unstable();
    blind.dedup_by_key(|b| b.0);
    let made = Made {
        body,
        faces,
        omitted,
        adjustments: notes,
        approximations,
        validation,
        extent_m,
        at_least_m,
        at_most_m,
        blind,
        turned,
        unsure: sides.unsure,
    };
    Ok(Ok(Built { made, inside_out, open: sides.open, backwards: plan.backwards(), proven: sides.proven }))
}
