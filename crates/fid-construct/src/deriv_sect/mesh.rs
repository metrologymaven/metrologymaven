//! Sections of triangle meshes (spec node `KRN.CONS.DERIV.SECT.MESH`).
//!
//! # Vertices in the plane
//!
//! [`plane_side`] decides exactly on which side of the plane a vertex lies, and one in the plane counts
//! as on the positive side. So a triangle is on one side or has exactly two crossed edges. An edge that
//! ends in the plane is crossed at that very vertex; every other one at a point computed from its two
//! end points taken in the order of their coordinates. The triangles at an edge therefore agree bit for
//! bit, and the numbering of the vertices has no influence. A face in the plane gives its outline if the
//! material is below the plane, and nothing if it is above; a triangle that only touches gives nothing.
//!
//! # Chains
//!
//! Crossings are nodes, named by the two vertex numbers of the edge in ascending order, or by the vertex
//! alone. A segment in the plane is there once, however many triangles end on it. Of other equal segments
//! that run the same way by the winding of their triangles the one of the lowest triangle is kept;
//! opposite ones are the two sides of a wall that touching bodies share, and both stay.
//!
//! Chains start at the nodes where an odd number of segments end, in the order of their coordinates, then
//! come the closed ones. A chain follows the winding where it can; if no segment leaves a node that way,
//! it takes one against it, so a triangle that is turned over does not break an outline. Where more than
//! two segments meet, the sharpest turn toward the material is taken and the way straight back last.
//! That keeps bodies that touch apart, whatever their position; it needs outward windings. A chain that
//! comes back to one of its nodes leaves the loop as a branch of its own, so no branch passes a node
//! twice. A loop with only two different points is the line between them.
//!
//! Open chains are then joined where they end at edges with the same coordinates, which gives connected
//! curves for a mesh whose triangles do not share vertices, as read from an STL file.
//!
//! Neighbouring points that rounding made equal become one, and what is no longer than the rounding of
//! its coordinates is dropped.

use core::cmp::Ordering;
use std::collections::{btree_map::Entry, BTreeMap, BTreeSet};

use fid_fit::contract::V3;
use fid_geo_types::Mesh;
use fid_num::pred::{orient2d, plane_side, Sign};
use fid_num::{red, NumError};

use super::model::{
    allocation_failed, plane_misses_surface, Exact, MeshView, SectionBranch, SectionParams, SectionPlane, SectionResult,
};
use crate::contract::ConstructError;

const OP: &str = "deriv_sect.mesh";
/// A curve that differs from its first point by no more than this share of the coordinates is a point.
const ROUNDING: f64 = 1e-15;
const BAD_TRIANGLES: ConstructError = ConstructError::InvalidParams { field: "triangles" };

/// The curves in which `plane` cuts `mesh`. They are exact but for the rounding of their points, so
/// nothing in the parameters has an influence.
///
/// # Errors
///
/// `PlaneMissesSurface` if no triangle is cut along a line, `Num` for a coordinate that is not finite,
/// `InvalidParams` for a triangle with a vertex that does not exist.
pub fn cut_mesh(mesh: &Mesh, plane: &SectionPlane, _params: &SectionParams) -> Result<SectionResult, ConstructError> {
    let count = usize::try_from(mesh.vertex_count()).map_err(|_| allocation_failed(OP))?;
    let at = |i: usize| u64::try_from(i).ok().and_then(|i| mesh.vertex(i)).ok_or(BAD_TRIANGLES);
    cut(count, &at, mesh.triangles(), plane)
}

/// [`cut_mesh`] for a mesh given as plain slices.
///
/// # Errors
///
/// As [`cut_mesh`].
pub fn cut_mesh_view(
    view: &MeshView<'_>,
    plane: &SectionPlane,
    _params: &SectionParams,
) -> Result<SectionResult, ConstructError> {
    let at = |i: usize| view.vertices.get(i).copied().ok_or(BAD_TRIANGLES);
    cut(view.vertices.len(), &at, view.triangles.iter().copied(), plane)
}

/// The two ends of the crossed edge, or one vertex twice.
type Node = (usize, usize);

/// A chain of nodes, each with its point; a closed one repeats the first at the end.
struct Line {
    closed: bool,
    nodes: Vec<(V3, Node)>,
    sources: Vec<u64>,
}

fn cut(
    count: usize,
    vertex: &dyn Fn(usize) -> Result<V3, ConstructError>,
    triangles: impl Iterator<Item = [u64; 3]>,
    plane: &SectionPlane,
) -> Result<SectionResult, ConstructError> {
    let mut sides = Vec::new();
    sides.try_reserve_exact(count).map_err(|_| allocation_failed(OP))?;
    for i in 0..count {
        sides.push(plane_side(plane.origin(), plane.normal(), vertex(i)?)?);
    }
    // Per segment, from where the winding goes up to where it goes down, the triangle found first.
    let mut found: BTreeMap<(Node, Node), u64> = BTreeMap::new();
    let mut points: BTreeMap<Node, V3> = BTreeMap::new();
    for (t, corners) in (0u64..).zip(triangles) {
        let mut ix = [0; 3];
        let mut side = [Sign::Zero; 3];
        for ((ix, side), corner) in ix.iter_mut().zip(&mut side).zip(corners) {
            *ix = usize::try_from(corner).map_err(|_| BAD_TRIANGLES)?;
            *side = *sides.get(*ix).ok_or(BAD_TRIANGLES)?;
        }
        let mut ends: [Option<Node>; 2] = [None; 2];
        for (a, b) in [(0, 1), (1, 2), (2, 0)] {
            if (side[a] == Sign::Neg) == (side[b] == Sign::Neg) {
                continue;
            }
            let node = match (side[a], side[b]) {
                (Sign::Zero, _) => (ix[a], ix[a]),
                (_, Sign::Zero) => (ix[b], ix[b]),
                _ if ix[a] < ix[b] => (ix[a], ix[b]),
                _ => (ix[b], ix[a]),
            };
            ends[usize::from(side[a] != Sign::Neg)] = Some(node);
        }
        let [Some(a), Some(b)] = ends else { continue };
        if a == b {
            continue;
        }
        for (i, j) in [a, b] {
            if let Entry::Vacant(place) = points.entry((i, j)) {
                let p = vertex(i)?.map(|x| x + 0.0);
                place.insert(if i == j { p } else { crossing(plane, p, vertex(j)?.map(|x| x + 0.0))? });
            }
        }
        let in_plane = a.0 == a.1 && b.0 == b.1;
        found.entry(if in_plane && b < a { (b, a) } else { (a, b) }).or_insert(t);
    }
    // Numbers the nodes by their coordinates.
    let mut order: Vec<(V3, Node)> = points.iter().map(|(n, p)| (*p, *n)).collect();
    order.sort_by(|a, b| compare(&a.0, &b.0).then(a.1.cmp(&b.1)));
    let number: BTreeMap<Node, usize> = order.iter().enumerate().map(|(i, (_, n))| (*n, i)).collect();
    let place = |n: &Node| number.get(n).copied().unwrap_or_default();
    let flat = order.iter().map(|(p, _)| plane.project_to_2d(*p)).collect::<Result<Vec<_>, _>>()?;
    let segments: Vec<Segment> = found
        .keys()
        .map(|(a, b)| {
            let ends = [place(a), place(b)];
            let in_plane = a.0 == a.1 && b.0 == b.1;
            Segment { ends, toward: [flat[ends[1]], flat[ends[0]]], directed: !in_plane }
        })
        .collect();
    let sources: Vec<u64> = found.values().copied().collect();
    let mut lines: Vec<Line> = chains(&flat, &segments)?
        .into_iter()
        .map(|chain| {
            let parts = chain.links.iter().map(|(i, forward)| {
                let [a, b] = segments[*i].ends;
                (vec![order[a], order[b]], vec![sources[*i]], *forward)
            });
            Line::of(chain.closed, parts)
        })
        .collect();
    let open: Vec<Line> = lines.extract_if(.., |l| !l.closed).collect();
    lines.extend(join(open, plane, vertex)?);
    let mut branches = Vec::new();
    for line in lines {
        let Some((closed, points, sources)) = line.finish() else { continue };
        let uv = points.iter().map(|p| plane.project_to_2d(*p)).collect::<Result<_, _>>()?;
        branches.push(SectionBranch { closed, uv, xyz: points, source_ids: sources });
    }
    if branches.is_empty() {
        return Err(plane_misses_surface());
    }
    SectionResult::new(*plane, branches)
}

fn compare(a: &V3, b: &V3) -> Ordering {
    a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])).then(a[2].total_cmp(&b[2]))
}

/// Where the edge from `a` to `b`, whose ends lie on different sides, meets the plane.
fn crossing(plane: &SectionPlane, a: V3, b: V3) -> Result<V3, ConstructError> {
    let (a, b) = if compare(&a, &b) == Ordering::Greater { (b, a) } else { (a, b) };
    let (o, n) = (plane.origin(), plane.normal());
    let rounded = |p: V3| red::dot(&n, &[p[0] - o[0], p[1] - o[1], p[2] - o[2]]);
    let (mut da, mut db) = (rounded(a)?, rounded(b)?);
    if !(da.is_finite() && db.is_finite() && da * db < 0.0) {
        // Rounding lost the side of an end.
        da = exact_distance(o, n, a)?;
        db = exact_distance(o, n, b)?;
    }
    let (da, db) = (da.abs(), db.abs());
    let (from, to, share) = if da >= db { (a, b, da / (da + db)) } else { (b, a, db / (da + db)) };
    // Both are zero only if every product underflowed.
    let share = if share.is_finite() { share } else { 0.5 };
    Ok(core::array::from_fn(|k| {
        let x = from[k] + share * (to[k] - from[k]);
        let (low, high) = if from[k] <= to[k] { (from[k], to[k]) } else { (to[k], from[k]) };
        // Rounding may carry the point past the end of the edge.
        let x = if x < low { low } else { x };
        (if x > high { high } else { x }) + 0.0
    }))
}

/// `n . (p - o)` with a relative error of one rounding or so.
fn exact_distance(o: V3, n: V3, p: V3) -> Result<f64, ConstructError> {
    let mut sum = Exact::default();
    for k in 0..3 {
        sum.add_product(n[k], p[k]);
        sum.add_product(n[k], 0.0 - o[k]);
    }
    let d = sum.estimate();
    if d.is_finite() {
        Ok(d)
    } else {
        Err(ConstructError::Num(NumError::Infinite { op: OP, index: None }))
    }
}

/// The segments of a chain in order, each with whether it runs forward.
struct Chain {
    closed: bool,
    links: Vec<(usize, bool)>,
}

/// A connection of two nodes.
struct Segment {
    ends: [usize; 2],
    /// The point to which it goes first from either end.
    toward: [[f64; 2]; 2],
    /// Whether it runs from the first end to the second by the winding, the material on its right.
    directed: bool,
}

/// How a segment leaves a node: the direction, the node to which it leads, the segment.
type Way = (usize, usize, usize);

/// Splits segments between nodes at the points `flat` into paths and loops that pass no node twice
/// (module documentation).
fn chains(flat: &[[f64; 2]], segments: &[Segment]) -> Result<Vec<Chain>, ConstructError> {
    let count = flat.len();
    // Per node the segment and the end of it that lies there.
    let mut at: Vec<Vec<(usize, usize)>> = vec![Vec::new(); count];
    for (i, s) in segments.iter().enumerate() {
        for end in [0, 1] {
            at[s.ends[end]].push((i, end));
        }
    }
    // Per node the unused ways along the winding and those against it, by direction.
    let mut free: Vec<[BTreeSet<Way>; 2]> = vec![[BTreeSet::new(), BTreeSet::new()]; count];
    let mut direction = vec![[0; 2]; segments.len()];
    for ((here, links), free) in flat.iter().zip(&mut at).zip(&mut free) {
        let toward = |l: &(usize, usize)| segments[l.0].toward[l.1];
        let mut failed = None;
        links.sort_by(|a, b| {
            turn(*here, toward(a), toward(b)).unwrap_or_else(|e| {
                failed = Some(e);
                Ordering::Equal
            })
        });
        if let Some(e) = failed {
            return Err(e);
        }
        let mut number = 0;
        for (k, l) in links.iter().enumerate() {
            if k > 0 && turn(*here, toward(&links[k - 1]), toward(l))? != Ordering::Equal {
                number += 1;
            }
            direction[l.0][l.1] = number;
            let s = &segments[l.0];
            free[usize::from(s.directed && l.1 == 1)].insert((number, s.ends[1 - l.1], l.0));
        }
    }
    let odd: Vec<usize> = (0..count).filter(|n| at[*n].len() % 2 == 1).collect();
    // Where the current chain passes a node.
    let mut position: Vec<Option<usize>> = vec![None; count];
    let mut out = Vec::new();
    for start in odd.into_iter().chain(0..count) {
        let mut nodes = vec![start];
        let mut links: Vec<(usize, bool)> = Vec::new();
        position[start] = Some(0);
        let mut here = start;
        loop {
            // The ways are in counter-clockwise order. Behind the one back come those on the right.
            let behind = links.last().map_or(0, |(i, forward)| direction[*i][usize::from(*forward)] + 1);
            let next = free[here]
                .iter()
                .find_map(|ways| ways.range((behind, 0, 0)..).chain(ways.range(..(behind, 0, 0))).next().copied());
            let Some((_, to, i)) = next else { break };
            let end = usize::from(segments[i].ends[0] != here);
            for (node, end, to) in [(here, end, to), (to, 1 - end, here)] {
                let against = usize::from(segments[i].directed && end == 1);
                free[node][against].remove(&(direction[i][end], to, i));
            }
            links.push((i, end == 0));
            if let Some(k) = position[to] {
                out.push(Chain { closed: true, links: links.split_off(k) });
                nodes.drain(k + 1..).for_each(|n| position[n] = None);
            } else {
                position[to] = Some(nodes.len());
                nodes.push(to);
            }
            here = to;
        }
        nodes.into_iter().for_each(|n| position[n] = None);
        // An open chain keeps the direction of its winding, which joining it to others needs.
        if links.iter().find(|(i, _)| segments[*i].directed).is_some_and(|(_, forward)| !forward) {
            links.reverse();
            links.iter_mut().for_each(|(_, forward)| *forward = !*forward);
        }
        if !links.is_empty() {
            out.push(Chain { closed: false, links });
        }
    }
    Ok(out)
}

/// Orders two points by the direction in which they lie from `here`, counter-clockwise from the first
/// axis. The comparison is exact.
fn turn(here: [f64; 2], a: [f64; 2], b: [f64; 2]) -> Result<Ordering, ConstructError> {
    let half = |p: [f64; 2]| {
        if p == here {
            0
        } else if p[1] > here[1] || (p[1] == here[1] && p[0] > here[0]) {
            1
        } else {
            2
        }
    };
    let by_half = half(a).cmp(&half(b));
    if by_half != Ordering::Equal || a == b || a == here {
        return Ok(by_half);
    }
    Ok(match orient2d(here, a, b)? {
        Sign::Pos => Ordering::Less,
        Sign::Zero => Ordering::Equal,
        Sign::Neg => Ordering::Greater,
    })
}

impl Line {
    /// Puts parts one after the other; each starts where the last one ended.
    fn of(closed: bool, parts: impl Iterator<Item = (Vec<(V3, Node)>, Vec<u64>, bool)>) -> Line {
        let mut line = Line { closed, nodes: Vec::new(), sources: Vec::new() };
        for (mut nodes, mut sources, forward) in parts {
            if !forward {
                nodes.reverse();
                sources.reverse();
            }
            line.nodes.extend(nodes.into_iter().skip(usize::from(!line.nodes.is_empty())));
            line.sources.extend(sources);
        }
        line
    }

    /// The branch without what rounding made equal: whether it is closed, its points and its sources.
    fn finish(self) -> Option<(bool, Vec<V3>, Vec<u64>)> {
        let mut points: Vec<V3> = Vec::with_capacity(self.nodes.len());
        let mut sources = Vec::with_capacity(self.sources.len());
        let mut nodes = self.nodes.into_iter().map(|(p, _)| p);
        points.extend(nodes.next());
        for (p, source) in nodes.zip(self.sources) {
            if points.last() != Some(&p) {
                points.push(p);
                sources.push(source);
            }
        }
        let mut closed = self.closed;
        if closed {
            points.pop();
            if points.len() == 2 {
                // Out and back.
                closed = false;
                sources = sources.into_iter().min().into_iter().collect();
            }
        }
        let first = *points.first()?;
        let long = points.iter().any(|p| (0..3).any(|k| (p[k] - first[k]).abs() > ROUNDING * first[k].abs()));
        long.then_some((closed, points, sources))
    }
}

/// Joins open lines that end at edges with the same coordinates.
fn join(
    open: Vec<Line>,
    plane: &SectionPlane,
    vertex: &dyn Fn(usize) -> Result<V3, ConstructError>,
) -> Result<Vec<Line>, ConstructError> {
    // An end by its point and by the coordinates of its edge in ascending order.
    let mut ends: Vec<[V3; 3]> = Vec::with_capacity(2 * open.len());
    for (point, (i, j)) in open.iter().flat_map(|l| [l.nodes.first(), l.nodes.last()]).flatten() {
        let (a, b) = (vertex(*i)?.map(|x| x + 0.0), vertex(*j)?.map(|x| x + 0.0));
        ends.push(if compare(&a, &b) == Ordering::Greater { [*point, b, a] } else { [*point, a, b] });
    }
    let by = |a: &[V3; 3], b: &[V3; 3]| {
        compare(&a[0], &b[0]).then_with(|| compare(&a[1], &b[1])).then_with(|| compare(&a[2], &b[2]))
    };
    let mut places = ends.clone();
    places.sort_by(by);
    places.dedup();
    let place = |e: &[V3; 3]| places.partition_point(|q| by(q, e) == Ordering::Less);
    let flat = places.iter().map(|e| plane.project_to_2d(e[0])).collect::<Result<Vec<_>, _>>()?;
    let mut segments = Vec::with_capacity(open.len());
    for (line, e) in open.iter().zip(ends.chunks_exact(2)) {
        // The second point from either end; a line has at least two.
        let second = |n: Option<&(V3, Node)>| plane.project_to_2d(n.map_or([0.0; 3], |n| n.0));
        let toward = [second(line.nodes.get(1))?, second(line.nodes.iter().rev().nth(1))?];
        segments.push(Segment { ends: [place(&e[0]), place(&e[1])], toward, directed: true });
    }
    let part = |(i, forward): &(usize, bool)| (open[*i].nodes.clone(), open[*i].sources.clone(), *forward);
    Ok(chains(&flat, &segments)?.iter().map(|c| Line::of(c.closed, c.links.iter().map(part))).collect())
}
