//! Thinning and refining (spec node `SCAN.MESHOP.DECIM`).
//!
//! # Thin
//!
//! Edges are collapsed one at a time in the order of their cost, equal costs by the number of input
//! vertices that the two ends stand for and then by lower and higher vertex number. On a flat face every
//! collapse costs nothing but rounding, which counts as nothing; without the second rule one vertex would
//! gather all others there, and every collapse would measure them all again. The cost of an edge is the sum of the squared distances of the joined vertex from
//! the planes of all input triangles that the two ends stand for (the quadric of Garland and
//! Heckbert with one unit weight per triangle [unverified citation detail]). The joined vertex goes
//! where that sum is least, or to the better end when that point is not well defined or is more than
//! an edge length away. It keeps the lower number and the channels of that vertex.
//!
//! A collapse is refused when
//!
//! - it would move a boundary vertex: an edge between two of them stays, and one with a single
//!   boundary vertex can only go to that vertex;
//! - the ends have a common neighbour besides the two opposite corners, so that an edge with more
//!   than two triangles or a doubled triangle would result;
//! - a triangle would turn by more than 78 degrees (cosine 0.2), from what it was before the collapse or from
//!   the input triangle it started as, or lose its area;
//! - with a deviation bound `d`: the joined vertex would be farther than `d` from the input surface,
//!   or an input vertex farther than `d` from the new triangles. Every removed vertex is kept with the
//!   triangle nearest to it, and those of the triangles that change are measured again.
//!
//! A refused edge is tried again when one of its ends changes.
//!
//! # Refine
//!
//! In every pass each edge longer than the limit that is the longest such edge of all its triangles
//! is halved, and its triangles with it (equal lengths by edge key). New vertices are midpoints of
//! input edges or of edges inside input triangles, so they stay on the measured facets, and no gaps
//! arise. With a selection the edges of its triangles are halved; a neighbour outside is only split
//! along with a shared edge.
use crate::cut::plane::{add_known, pick, pick_rows};
use crate::edit::{add, cross, dot, edge, edges, norm, scale, sub, vertices, Result, Tri, BAD, STALE, V};
use crate::facing::{facing_from, nearest, Nearest};
use crate::{
    MeshOp, MeshOpBuilder, MeshOpError, MeshOpOutput, OpParams, ParamsWriter, Registered, TriRef, VerifiedMeshView,
};
use fid_geo_dist::mesh::{closest_on_triangle, TriangleFoot};
use fid_geo_dist::{MeshProjection, MeshQuery, MeshTarget};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::TriangleAttrs;
use fid_types::{Determinism, Digest};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Most triangles a refinement may make.
pub const MAX_TRIANGLES: usize = 200_000_000;

/// Why thinning stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The target count was reached.
    Target,
    /// No further collapse keeps the boundary, the bound and the shape.
    NoCollapse,
}
impl Stop {
    pub fn as_str(self) -> &'static str {
        match self {
            Stop::Target => "target_reached",
            Stop::NoCollapse => "no_admissible_collapse",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThinReport {
    pub before: u64,
    pub after: u64,
    pub stop: Stop,
    /// The largest distance of an output vertex from the input surface in metres.
    pub output_to_input: f64,
    /// The largest distance of an input vertex from the output surface in metres: shape that is gone.
    pub input_to_output: f64,
    /// A bound of the distance of every place on the input surface from the output surface in metres.
    pub inside: f64,
}
impl ThinReport {
    /// The largest of the three distances.
    pub fn surface_distance(&self) -> f64 {
        let d = self.max_distance();
        if self.inside > d {
            self.inside
        } else {
            d
        }
    }
    /// The larger of the two distances at vertices.
    pub fn max_distance(&self) -> f64 {
        if self.input_to_output > self.output_to_input {
            self.input_to_output
        } else {
            self.output_to_input
        }
    }
}

/// Which mesh a parameter record belongs to.
enum Params {
    Thin { target: Option<u64>, deviation: Option<f64>, selection: Option<Digest>, distance: f64 },
    Refine { max_edge: f64, selection: Option<Digest> },
}
impl OpParams for Params {
    fn write(&self, w: &mut ParamsWriter) -> Result<()> {
        let selection = match self {
            Params::Thin { target, deviation, selection, distance } => {
                w.f64("max_surface_distance", *distance)?;
                if let Some(n) = target {
                    w.u64("target_triangles", *n)?;
                }
                if let Some(d) = deviation {
                    w.f64("max_deviation", *d)?;
                }
                selection
            }
            Params::Refine { max_edge, selection } => {
                w.f64("max_edge", *max_edge)?;
                selection
            }
        };
        if let Some(s) = selection {
            w.str("selection", s.as_str())?;
        }
        Ok(())
    }
}

/// Points, the input vertex each has its channels from, and triangles with the input triangles they
/// come from: their own and, if they took over the area of a synthesized one, that.
struct Shape {
    points: Vec<V>,
    rows: Vec<usize>,
    triangles: Vec<(Tri, u64, Option<u64>)>,
    lost: Lost,
}

/// Where thinning displaced the surface, in output triangles.
#[derive(Default)]
struct Lost {
    /// Triangle, distance and reach.
    raised: Vec<(u64, f64, f64)>,
    /// An input triangle, an output triangle near it and how far the two can be apart.
    absorbed: Vec<(u64, u64, f64)>,
}

fn write(
    shape: &Shape,
    inputs: &[VerifiedMeshView<'_>],
    params: &Params,
    out: &mut MeshOpBuilder<'_, '_>,
) -> Result<()> {
    let mesh = inputs.first().ok_or(MeshOpError::NoInput)?.mesh();
    for (&p, &row) in shape.points.iter().zip(&shape.rows) {
        if let Params::Thin { .. } = params {
            let id = out.add_vertex(p)?;
            out.keeps(0, row as u64, id)?;
        } else {
            add_known(mesh, p, row, out)?;
        }
    }
    if let Params::Thin { distance, .. } = params {
        out.displaced(*distance)?;
        for &(t, amount, reach) in &shape.lost.raised {
            out.raise(t, amount, reach)?;
        }
    }
    for &(t, own, other) in &shape.triangles {
        let own = TriRef::new(0, own);
        match other {
            Some(o) => out.derive_triangle(&[own, TriRef::new(0, o)], t)?,
            None => out.derive_triangle(&[own], t)?,
        };
    }
    for &(source, t, extra) in &shape.lost.absorbed {
        out.absorbs(TriRef::new(0, source), t, extra)?;
    }
    out.set_vertex_attrs(pick_rows(mesh.vertex_attrs(), &shape.rows)?);
    let from = || shape.triangles.iter().map(|t| t.1 as usize);
    let attrs = mesh.triangle_attrs();
    out.set_triangle_attrs(TriangleAttrs {
        scanner_id: pick(&attrs.scanner_id, from()),
        quality: pick(&attrs.quality, from()),
    });
    Ok(())
}

macro_rules! operation {
    ($op:ident, $id:literal) => {
        struct $op<'a>(&'a Shape);
        impl MeshOp for $op<'_> {
            const ID: &'static str = $id;
            const DETERMINISM: Determinism = Determinism::D0;
            type Params = Params;
            fn run(&self, inputs: &[VerifiedMeshView<'_>], p: &Params, out: &mut MeshOpBuilder<'_, '_>) -> Result<()> {
                write(self.0, inputs, p, out)
            }
        }
    };
}
operation!(ThinOp, "mesh.thin@1");
operation!(RefineOp, "mesh.refine@1");

// ------------------------------------------------------------------ thin

/// The sum of squared distances from planes: `x' a x + 2 b x + c`, relative to a fixed origin.
#[derive(Clone, Copy, Default)]
struct Quadric {
    /// xx, xy, xz, yy, yz, zz.
    a: [f64; 6],
    b: V,
    c: f64,
}
impl Quadric {
    fn plane(n: V, p: V) -> Quadric {
        let d = 0. - dot(n, p);
        Quadric {
            a: [n[0] * n[0], n[0] * n[1], n[0] * n[2], n[1] * n[1], n[1] * n[2], n[2] * n[2]],
            b: scale(n, d),
            c: d * d,
        }
    }
    fn plus(&self, o: &Quadric) -> Quadric {
        Quadric { a: std::array::from_fn(|i| self.a[i] + o.a[i]), b: add(self.b, o.b), c: self.c + o.c }
    }
    fn times(&self, x: V) -> V {
        let a = &self.a;
        [
            a[0] * x[0] + a[1] * x[1] + a[2] * x[2],
            a[1] * x[0] + a[3] * x[1] + a[4] * x[2],
            a[2] * x[0] + a[4] * x[1] + a[5] * x[2],
        ]
    }
    fn at(&self, x: V) -> f64 {
        let v = dot(x, self.times(x)) + 2. * dot(self.b, x) + self.c;
        if v > 0. {
            v
        } else {
            0.
        }
    }
    /// The point of least cost, if the three planes that matter are not nearly parallel.
    fn least(&self) -> Option<V> {
        let [xx, xy, xz, yy, yz, zz] = self.a;
        let rows = [[xx, xy, xz], [xy, yy, yz], [xz, yz, zz]];
        let co = [cross(rows[1], rows[2]), cross(rows[2], rows[0]), cross(rows[0], rows[1])];
        let det = dot(rows[0], co[0]);
        let trace = xx + yy + zz;
        if det.abs() <= 1e-6 * trace * trace * trace {
            return None;
        }
        let x: V =
            std::array::from_fn(|i| 0. - (co[0][i] * self.b[0] + co[1][i] * self.b[1] + co[2][i] * self.b[2]) / det);
        x.iter().all(|v| v.is_finite()).then_some(x)
    }
}

/// Whether two normals differ by an angle with a cosine of at least 0.2. False for a zero one.
fn faces(m: V, n: V) -> bool {
    let d = dot(m, n);
    d > 0. && d * d >= 0.04 * dot(m, m) * dot(n, n)
}

/// A cost that orders by total order.
#[derive(Clone, Copy, PartialEq)]
struct Cost(f64);
impl Eq for Cost {}
impl PartialOrd for Cost {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Cost {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&o.0)
    }
}

/// A cost that is only rounding, in square metres: one nanometre.
const NOTHING: f64 = 1e-18;

/// Cost, input vertices gathered, lower vertex, higher vertex, and the state of both when it was entered.
type Entry = Reverse<(Cost, u32, u32, u32, u32, u32)>;

struct Thinner<'t, 'm> {
    points: Vec<V>,
    quadrics: Vec<Quadric>,
    triangles: Vec<Tri>,
    alive: Vec<bool>,
    around: Vec<Vec<u32>>,
    fixed: Vec<bool>,
    free: Vec<bool>,
    state: Vec<u32>,
    /// The number of input vertices that each vertex stands for.
    gathered: Vec<u32>,
    taint: Vec<Option<u64>>,
    synthesized: Vec<bool>,
    heap: BinaryHeap<Entry>,
    surface: &'t MeshTarget<'m>,
    deviation: Option<f64>,
    left: usize,
    /// The normal of each triangle in the input, not of unit length.
    first: Vec<V>,
    /// The removed input vertices nearest to each triangle; empty without a bound.
    lost: Vec<Vec<V>>,
}

impl Thinner<'_, '_> {
    /// Where the edge goes and what it costs.
    fn place(&self, a: usize, b: usize) -> Option<(V, f64)> {
        let q = self.quadrics[a].plus(&self.quadrics[b]);
        let (pa, pb) = (self.points[a], self.points[b]);
        match (self.fixed[a], self.fixed[b]) {
            (true, true) => return None,
            (true, false) => return Some((pa, q.at(pa))),
            (false, true) => return Some((pb, q.at(pb))),
            _ => {}
        }
        let mut best = if q.at(pb) < q.at(pa) { (pb, q.at(pb)) } else { (pa, q.at(pa)) };
        if let Some(x) = q.least() {
            let (d, e) = (sub(x, pa), sub(pb, pa));
            if dot(d, d) <= dot(e, e) && q.at(x) < best.1 {
                best = (x, q.at(x));
            }
        }
        Some(best)
    }

    fn enter(&mut self, a: usize, b: usize) {
        let (a, b) = (a.min(b), a.max(b));
        if !(self.free[a] && self.free[b]) {
            return;
        }
        if let Some((_, cost)) = self.place(a, b) {
            let cost = Cost(if cost < NOTHING { 0. } else { cost });
            let gathered = self.gathered[a].saturating_add(self.gathered[b]);
            self.heap.push(Reverse((cost, gathered, a as u32, b as u32, self.state[a], self.state[b])));
        }
    }

    fn neighbours(&self, v: usize) -> Vec<u32> {
        let mut out: Vec<u32> = self.around[v]
            .iter()
            .flat_map(|&t| self.triangles[t as usize])
            .map(|w| w as u32)
            .filter(|&w| w as usize != v)
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Whether the triangles at `v` that do not hold `other` survive a move to `to`.
    fn keeps_shape(&self, v: usize, other: usize, to: V) -> bool {
        self.around[v].iter().all(|&i| {
            let t = self.triangles[i as usize];
            if t.contains(&(other as u64)) {
                return true;
            }
            let old = t.map(|w| self.points[w as usize]);
            let new = t.map(|w| if w as usize == v { to } else { self.points[w as usize] });
            let n = |p: [V; 3]| cross(sub(p[1], p[0]), sub(p[2], p[0]));
            let (m, n) = (n(old), n(new));
            faces(m, n) && faces(self.first[i as usize], n)
        })
    }

    /// With a bound: the input vertices of the triangles that change and the triangle each is nearest
    /// to after the collapse. `None` when one is too far.
    fn reassign(&mut self, a: usize, b: usize, to: V, d: f64) -> Result<Option<Vec<(u32, V)>>> {
        let mut fan: Vec<(u32, [V; 3])> = Vec::new();
        let mut points = vec![(self.points[a], None), (self.points[b], None)];
        for (v, other) in [(a, b), (b, a)] {
            for &i in &self.around[v] {
                let t = self.triangles[i as usize];
                let doomed = t.contains(&(other as u64));
                // The two that go are met from both ends.
                if !doomed || v == a {
                    points.extend(self.lost[i as usize].iter().enumerate().map(|(k, &p)| (p, Some((i as usize, k)))));
                }
                if !doomed {
                    fan.push((i, t.map(|w| if w as usize == v { to } else { self.points[w as usize] })));
                }
            }
        }
        // Worth their cost only for many points.
        let walls = if points.len() > 8 { fan.iter().map(|f| walls(f.1)).collect::<Result<_>>()? } else { Vec::new() };
        let mut last = 0;
        let mut out = Vec::with_capacity(points.len());
        for (p, at) in points {
            // The least distance, and of equal ones the first in the fan. It is most often the triangle that
            // the point before was nearest to.
            let mut best = (d * d, None);
            let mut within = d;
            for k in std::iter::once(last).chain(0..fan.len()) {
                let Some(&(_, [x, y, z])) = fan.get(k) else { continue };
                if walls.get(k).is_some_and(|w| beyond(w, p, within)) {
                    continue;
                }
                let foot = closest_on_triangle(p, x, y, z).map_err(|e| MeshOpError::Op { code: e.code() })?;
                if foot.dist2 < best.0 || (foot.dist2 == best.0 && best.1.is_none_or(|b| k < b)) {
                    best = (foot.dist2, Some(k));
                    within = root(foot.dist2)?;
                }
            }
            match best.1 {
                Some(k) => {
                    last = k;
                    out.push((fan[k].0, p));
                }
                None => {
                    // The order of these points changes no result. The next try begins with this one.
                    if let Some((i, k)) = at {
                        self.lost[i].swap(0, k);
                    }
                    return Ok(None);
                }
            }
        }
        Ok(Some(out))
    }

    fn collapse(&mut self, a: usize, b: usize) -> Result<bool> {
        let Some((to, _)) = self.place(a, b) else { return Ok(false) };
        let shared: Vec<u32> =
            self.around[a].iter().copied().filter(|&t| self.triangles[t as usize].contains(&(b as u64))).collect();
        let (na, nb) = (self.neighbours(a), self.neighbours(b));
        let common = na.iter().filter(|v| nb.binary_search(v).is_ok()).count();
        if shared.len() != 2 || common != 2 || !self.keeps_shape(a, b, to) || !self.keeps_shape(b, a, to) {
            return Ok(false);
        }
        if let Some(d) = self.deviation {
            let query = MeshQuery { max_distance: Some(d), subset: None };
            let near = self.surface.closest(to, &query).map_err(|e| MeshOpError::Op { code: e.code() })?;
            if matches!(near, MeshProjection::NoHit) {
                return Ok(false);
            }
            let Some(moved) = self.reassign(a, b, to, d)? else { return Ok(false) };
            for v in [a, b] {
                for k in 0..self.around[v].len() {
                    self.lost[self.around[v][k] as usize].clear();
                }
            }
            for (i, p) in moved {
                self.lost[i as usize].push(p);
            }
        }
        let mut taint = None;
        for &t in &shared {
            let i = t as usize;
            self.alive[i] = false;
            self.left -= 1;
            taint = taint.or(if self.synthesized[i] { Some(u64::from(t)) } else { self.taint[i] });
            for v in self.triangles[i] {
                self.around[v as usize].retain(|&x| x != t);
            }
        }
        for t in std::mem::take(&mut self.around[b]) {
            for v in &mut self.triangles[t as usize] {
                if *v == b as u64 {
                    *v = a as u64;
                }
            }
            self.around[a].push(t);
        }
        for &t in &self.around[a] {
            let slot = &mut self.taint[t as usize];
            *slot = slot.or(taint);
        }
        self.points[a] = to;
        self.quadrics[a] = self.quadrics[a].plus(&self.quadrics[b]);
        self.fixed[a] |= self.fixed[b];
        self.gathered[a] = self.gathered[a].saturating_add(self.gathered[b]);
        self.state[a] += 1;
        self.state[b] += 1;
        for v in self.neighbours(a) {
            self.enter(a, v as usize);
        }
        Ok(true)
    }
}

/// `mesh.thin@1`: a target count, a deviation bound in metres, or both. `free` flags the vertices that
/// may move, with the digest that names the selection. `threads` measure the result; the collapses go one
/// after the other. Their number changes nothing but the time.
pub fn thin(
    input: VerifiedMeshView<'_>,
    target: Option<u64>,
    deviation: Option<f64>,
    selection: Option<(&[bool], Digest)>,
    threads: usize,
) -> Result<(MeshOpOutput, ThinReport)> {
    if target.is_none() && deviation.is_none()
        || target == Some(0)
        || deviation.is_some_and(|d| !(d.is_finite() && d > 0.))
    {
        return Err(BAD);
    }
    let mesh = input.mesh();
    let points = vertices(mesh)?;
    let triangles: Vec<Tri> = mesh.triangles().collect();
    if selection.is_some_and(|(s, _)| s.len() != points.len()) {
        return Err(STALE);
    }
    if u32::try_from(triangles.len()).is_err() || u32::try_from(points.len()).is_err() {
        return Err(MeshOpError::LimitExceeded);
    }
    let failed = |code| MeshOpError::Op { code };
    let ids: Vec<u64> = (0..mesh.triangle_count()).collect();
    let bvh = PrimitiveBvh::build(mesh, &ids, 1).map_err(|e| failed(e.code()))?;
    let surface = MeshTarget::new(mesh, &bvh).map_err(|e| failed(e.code()))?;
    let mut quadrics = vec![Quadric::default(); points.len()];
    let mut around = vec![Vec::new(); points.len()];
    // Coordinates relative to the first vertex keep the quadrics small.
    let origin = points.first().copied().unwrap_or_default();
    let points: Vec<V> = points.iter().map(|&p| sub(p, origin)).collect();
    let mut first = Vec::with_capacity(triangles.len());
    for (i, t) in triangles.iter().enumerate() {
        let p = t.map(|v| points[v as usize]);
        let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
        first.push(n);
        let len = norm(n)?;
        let q = if len > 0. { Quadric::plane(scale(n, 1. / len), p[0]) } else { Quadric::default() };
        for v in *t {
            quadrics[v as usize] = quadrics[v as usize].plus(&q);
            around[v as usize].push(i as u32);
        }
    }
    let used: Vec<bool> = around.iter().map(|a| !a.is_empty()).collect();
    let table = edges(mesh);
    let mut fixed = vec![false; points.len()];
    for (e, list) in &table {
        if list.len() != 2 {
            e.iter().for_each(|&v| fixed[v as usize] = true);
        }
    }
    let synthesized: Vec<bool> = ids.iter().map(|&t| input.synthesized(t) == Some(true)).collect();
    let count = triangles.len();
    // The input surface in the moved coordinates.
    let moved = fid_geo_types::Mesh::from_points(mesh.frame(), &points, &triangles).map_err(MeshOpError::Geometry)?;
    let moved_bvh = PrimitiveBvh::build(&moved, &ids, 1).map_err(|e| failed(e.code()))?;
    let moved_surface = MeshTarget::new(&moved, &moved_bvh).map_err(|e| failed(e.code()))?;
    let mut work = Thinner {
        free: selection.map_or_else(|| vec![true; points.len()], |(s, _)| s.to_vec()),
        state: vec![0; points.len()],
        gathered: vec![1; points.len()],
        points,
        quadrics,
        taint: vec![None; count],
        alive: vec![true; count],
        triangles,
        around,
        fixed,
        synthesized,
        heap: BinaryHeap::new(),
        surface: &moved_surface,
        deviation,
        left: count,
        first,
        lost: vec![Vec::new(); if deviation.is_some() { count } else { 0 }],
    };
    for e in table.keys() {
        work.enter(e[0] as usize, e[1] as usize);
    }
    let goal = target.unwrap_or(0) as usize;
    let mut steps = 0u64;
    while work.left > goal {
        if steps.is_multiple_of(64) {
            input.poll()?;
        }
        steps += 1;
        let Some(Reverse((_, _, a, b, sa, sb))) = work.heap.pop() else { break };
        let (a, b) = (a as usize, b as usize);
        if work.state[a] == sa && work.state[b] == sb {
            work.collapse(a, b)?;
        }
    }
    let mut new = vec![u64::MAX; work.points.len()];
    let mut shape = Shape { points: Vec::new(), rows: Vec::new(), triangles: Vec::new(), lost: Lost::default() };
    let live: Vec<usize> = (0..count).filter(|&i| work.alive[i]).collect();
    for v in live.iter().flat_map(|&i| work.triangles[i]) {
        new[v as usize] = 0;
    }
    let mut max_distance = 0.;
    let mut off = Vec::new();
    for (v, id) in new.iter_mut().enumerate().filter(|(_, id)| **id == 0) {
        *id = shape.points.len() as u64;
        // An unmoved vertex keeps its exact coordinates.
        let still = mesh.vertex(v as u64).filter(|&p| sub(p, origin) == work.points[v]);
        let p = still.unwrap_or_else(|| add(work.points[v], origin));
        if still.is_none() {
            let query = MeshQuery { max_distance: None, subset: None };
            if let MeshProjection::Hit(h) = surface.closest(p, &query).map_err(|e| failed(e.code()))? {
                off.push((*id, h.dist));
                if h.dist > max_distance {
                    max_distance = h.dist;
                }
            }
        }
        shape.points.push(p);
        shape.rows.push(v);
    }
    for i in live {
        shape.triangles.push((work.triangles[i].map(|v| new[v as usize]), i as u64, work.taint[i]));
    }
    let stop = if work.left <= goal { Stop::Target } else { Stop::NoCollapse };
    let made: Vec<Tri> = shape.triangles.iter().map(|t| t.0).collect();
    let output = fid_geo_types::Mesh::from_points(mesh.frame(), &shape.points, &made).map_err(MeshOpError::Geometry)?;
    let ids: Vec<u64> = (0..output.triangle_count()).collect();
    let made_bvh = PrimitiveBvh::build(&output, &ids, 1).map_err(|e| failed(e.code()))?;
    let output = MeshTarget::new(&output, &made_bvh).map_err(|e| failed(e.code()))?;
    let mut input_to_output = 0.;
    // The nearest triangle of every input vertex.
    let mut to_output: Vec<Option<Nearest>> = Vec::with_capacity(used.len());
    for (v, used) in (0u64..).zip(&used) {
        if v.is_multiple_of(256) {
            input.poll()?;
        }
        // A vertex without a triangle belongs to no surface.
        let hit = if *used { nearest(&output, mesh.vertex(v).ok_or(BAD)?)? } else { None };
        if let Some(h) = hit.filter(|h| h.dist > input_to_output) {
            input_to_output = h.dist;
        }
        to_output.push(hit);
    }
    let far: BTreeMap<u64, f64> = off.into_iter().collect();
    for (t, d) in made.iter().enumerate().flat_map(|(t, c)| c.map(|v| (t, v))) {
        if let Some(&d) = far.get(&d) {
            shape.lost.raised.push((t as u64, d, d));
        }
    }
    let mut inside = 0.;
    let poll = || input.poll();
    let near = Target::new(&output, &made_bvh, (mesh, &bvh), &poll)?;
    let followed = !input.view().shifts().is_empty();
    for found in distances(&input, &near, &to_output, followed, threads)? {
        inside = if found.inside > inside { found.inside } else { inside };
        shape.lost.raised.extend(found.lost.raised);
        shape.lost.absorbed.extend(found.lost.absorbed);
    }
    let report = ThinReport {
        before: count as u64,
        after: work.left as u64,
        stop,
        output_to_input: max_distance,
        input_to_output,
        inside,
    };
    let distance = report.surface_distance();
    let params = Params::Thin { target, deviation, selection: selection.map(|(_, d)| d), distance };
    Ok((Registered::new(ThinOp(&shape))?.run(&[input], &params)?, report))
}

/// Input triangles that a thread takes at a time in [`distances`].
const BLOCK: usize = 512;

/// What [`distances`] finds for one block of input triangles.
#[derive(Default)]
struct Found {
    inside: f64,
    lost: Lost,
}

/// [`surface_distance`] of all input triangles, by blocks in their order. Each triangle is measured by itself,
/// so neither the number of threads nor their speed changes anything.
fn distances(
    input: &VerifiedMeshView<'_>,
    target: &Target<'_, '_>,
    first: &[Option<Nearest>],
    followed: bool,
    threads: usize,
) -> Result<Vec<Found>> {
    let triangles: Vec<Tri> = input.mesh().triangles().collect();
    let next = AtomicUsize::new(0);
    // Every block that this thread got, until none is left or one fails.
    let work = || {
        let mut out = Vec::new();
        loop {
            let k = next.fetch_add(1, Ordering::Relaxed);
            let from = k.saturating_mul(BLOCK);
            let Some(block) = triangles.get(from..).filter(|b| !b.is_empty()) else { return out };
            let found = input.poll().and_then(|()| {
                let mut found = Found::default();
                for (i, t) in (from as u64..).zip(block.iter().take(BLOCK)) {
                    distance(input.mesh(), target, first, followed, (i, *t), &mut found)?;
                }
                Ok(found)
            });
            let failed = found.is_err();
            out.push((k, found));
            if failed {
                next.store(triangles.len(), Ordering::Relaxed);
                return out;
            }
        }
    };
    let mut all: Vec<(usize, Result<Found>)> = if threads > 1 {
        std::thread::scope(|s| {
            // One that cannot be started leaves its blocks to the others.
            let started: Vec<_> =
                (1..threads).filter_map(|_| std::thread::Builder::new().spawn_scoped(s, work).ok()).collect();
            let mut all = work();
            for thread in started {
                all.extend(thread.join().map_err(|_| BAD)?);
            }
            Ok::<_, MeshOpError>(all)
        })?
    } else {
        work()
    };
    all.sort_unstable_by_key(|(k, _)| *k);
    all.into_iter().map(|(_, found)| found).collect()
}

/// [`surface_distance`] of one input triangle.
fn distance(
    mesh: &fid_geo_types::Mesh,
    target: &Target<'_, '_>,
    first: &[Option<Nearest>],
    followed: bool,
    (i, t): (u64, Tri),
    found: &mut Found,
) -> Result<()> {
    let mut p = [([0.; 3], 0, 0., [0.; 3]); 3];
    let mut at = [[0.; 3]; 3];
    for (p, v) in at.iter_mut().zip(t) {
        *p = mesh.vertex(v).ok_or(BAD)?;
    }
    let (u, v, w) = (sub(at[1], at[0]), sub(at[2], at[0]), sub(at[2], at[1]));
    let mut side = Side { normal: cross(u, v), edge: 0. };
    for e in [u, v, w] {
        let e = norm(e)?;
        side.edge = if e > side.edge { e } else { side.edge };
    }
    for ((p, q), v) in p.iter_mut().zip(at).zip(t) {
        let first = first.get(v as usize).copied().flatten().ok_or(BAD)?;
        *p = target.facing(q, first, side)?;
    }
    let mut hit = |t: u64, amount: f64, edge: f64| {
        found.inside = if amount > found.inside { amount } else { found.inside };
        if amount > 0. {
            found.lost.raised.push((t, amount, edge + amount));
        }
        if followed {
            found.lost.absorbed.push((i, t, edge + amount));
        }
    };
    surface_distance(target, side, p, HALVINGS, None, &mut hit)
}

/// Halvings of a triangle in [`surface_distance`].
const HALVINGS: u32 = 4;
/// A triangle lower than this has no normal, in metres.
const THIN: f64 = 1e-10;
/// A part of the bound that is only its own looseness and not worth another halving, in metres.
const LOOSE: f64 = 1e-7;

/// A place, the surface triangle nearest to it, its distance and its foot.
type Near = (V, u64, f64, V);

/// The surface that distances are taken from, with its boundary: the edges without exactly two triangles.
struct Target<'t, 'm> {
    surface: &'t MeshTarget<'m>,
    bvh: &'t PrimitiveBvh,
    /// By triangle the ends of such an edge and whether it has one triangle.
    boundary: Vec<Vec<(V, V, bool)>>,
    /// [`normal`] of every triangle.
    normals: Vec<Option<(V, V)>>,
    /// [`walls`] of every triangle.
    walls: Vec<Walls>,
    input: (&'t fid_geo_types::Mesh, &'t PrimitiveBvh),
    /// Fails once the caller has cancelled.
    poll: &'t (dyn Fn() -> Result<()> + Sync),
    /// No place of the input is further than this from any place of the surface.
    size: f64,
}

/// The input triangle that a piece is of: its normal of any length and its longest edge.
#[derive(Clone, Copy)]
struct Side {
    normal: V,
    edge: f64,
}

/// The diagonal of the box around the vertices.
fn extent(mesh: &fid_geo_types::Mesh) -> Result<f64> {
    let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for p in (0..mesh.vertex_count()).filter_map(|v| mesh.vertex(v)) {
        for k in 0..3 {
            low[k] = if p[k] < low[k] { p[k] } else { low[k] };
            high[k] = if p[k] > high[k] { p[k] } else { high[k] };
        }
    }
    norm(sub(high, low))
}

/// The normal of a triangle and its first corner; `None` if it is so thin that its normal is only rounding.
fn normal(mesh: &fid_geo_types::Mesh, t: u64) -> Result<Option<(V, V)>> {
    let [a, b, c] = mesh.triangle(t).ok_or(BAD)?.map(|v| mesh.vertex(v).unwrap_or_default());
    let n = cross(sub(b, a), sub(c, a));
    let len = norm(n)?;
    let mut long = 0.;
    for side in [sub(b, a), sub(c, b), sub(a, c)] {
        let side = norm(side)?;
        long = if side > long { side } else { long };
    }
    Ok((len > THIN * long).then(|| (scale(n, 1. / len), a)))
}

/// Three directions of unit length in the plane of a triangle, away from it over each edge, and how far the
/// triangle reaches in each. A place further out than that is at least as far from the triangle. This holds
/// for any directions, however thin the triangle is.
type Walls = [(V, f64); 3];
fn walls([a, b, c]: [V; 3]) -> Result<Walls> {
    let mut out = [([0.; 3], 0.); 3];
    for (slot, [p, q, r]) in out.iter_mut().zip([[a, b, c], [b, c, a], [c, a, b]]) {
        let (e, w) = (sub(q, p), sub(p, r));
        let long = dot(e, e);
        let d = if long > 0. { sub(w, scale(e, dot(w, e) / long)) } else { w };
        let len = norm(d)?;
        if len > 0. {
            let d = scale(d, 1. / len);
            let most =
                [p, q, r].map(|v| dot(d, v)).into_iter().fold(f64::NEG_INFINITY, |m, x| if x > m { x } else { m });
            *slot = (d, most);
        }
    }
    Ok(out)
}
/// Whether a place is certainly further than `dist` from the triangle with these walls. The margin is more than
/// the rounding of the two heights and of the distance, which grows with how far away from the origin they are.
fn beyond(walls: &Walls, q: V, dist: f64) -> bool {
    let rounding = 16. * f64::EPSILON * (q[0].abs() + q[1].abs() + q[2].abs() + dist);
    walls.iter().any(|&(d, most)| dot(d, q) - most > dist + THIN + rounding)
}
/// The root as the projection takes it.
fn root(x: f64) -> Result<f64> {
    fid_num::f::sqrt(x).map_err(|_| BAD)
}

/// The triangles of the surface near a piece: all whose boxes are within `reach` of `at`, ascending.
struct Around {
    at: V,
    reach: f64,
    list: Vec<u64>,
}
impl Around {
    /// Whether it has every triangle whose box is within `r` of `q`.
    fn holds(&self, q: V, r: f64) -> bool {
        norm(sub(q, self.at)).is_ok_and(|away| (away + r) * (1. + 1e-9) + THIN <= self.reach)
    }
}

impl<'t, 'm> Target<'t, 'm> {
    fn new(
        surface: &'t MeshTarget<'m>,
        bvh: &'t PrimitiveBvh,
        input: (&'t fid_geo_types::Mesh, &'t PrimitiveBvh),
        poll: &'t (dyn Fn() -> Result<()> + Sync),
    ) -> Result<Target<'t, 'm>> {
        let mesh = surface.mesh();
        let mut boundary = vec![Vec::new(); mesh.triangle_count() as usize];
        for (e, list) in edges(mesh).iter().filter(|(_, list)| list.len() != 2) {
            let ends = (mesh.vertex(e[0]).ok_or(BAD)?, mesh.vertex(e[1]).ok_or(BAD)?, list.len() == 1);
            for t in list {
                boundary.get_mut(*t).ok_or(BAD)?.push(ends);
            }
        }
        let normals = (0..mesh.triangle_count()).map(|t| normal(mesh, t)).collect::<Result<_>>()?;
        let walls =
            mesh.triangles().map(|t| walls(t.map(|v| mesh.vertex(v).unwrap_or_default()))).collect::<Result<_>>()?;
        Ok(Target { surface, bvh, boundary, normals, walls, input, poll, size: extent(input.0)? + extent(mesh)? })
    }

    /// All triangles whose boxes are within `reach` of `at`, taken from `wider` if that holds them all.
    fn near(&self, at: V, reach: f64, wider: Option<&Around>) -> Result<Around> {
        let failed = |code| MeshOpError::Op { code };
        let list = match wider.filter(|w| w.holds(at, reach)) {
            Some(w) => self.bvh.sphere_among(&w.list, at, reach).map_err(|e| failed(e.code()))?.collect(),
            None => self.bvh.sphere(at, reach).map_err(|e| failed(e.code()))?,
        };
        Ok(Around { at, reach, list })
    }

    /// [`nearest`], looked for in `around` first, beginning with `guess`. The nearest triangle has the least
    /// distance and of those the lowest number, so it does not depend on the way it is found.
    fn closest(&self, q: V, around: &Around, guess: [u64; 2]) -> Result<Nearest> {
        let mesh = self.surface.mesh();
        let failed = |code| MeshOpError::Op { code };
        let mut best: Option<(TriangleFoot, u64, f64)> = None;
        for t in guess.into_iter().chain(around.list.iter().copied()) {
            if let Some((_, _, dist)) = best {
                if beyond(self.walls.get(t as usize).ok_or(BAD)?, q, dist) {
                    continue;
                }
            }
            let [a, b, c] = mesh.triangle(t).ok_or(BAD)?.map(|v| mesh.vertex(v).unwrap_or_default());
            let f = closest_on_triangle(q, a, b, c).map_err(|e| failed(e.code()))?;
            if best.is_none_or(|(b, s, _)| f.dist2 < b.dist2 || (f.dist2 == b.dist2 && t < s)) {
                best = Some((f, t, root(f.dist2)?));
            }
        }
        match best {
            Some((f, tri, dist)) if around.holds(q, dist) => {
                Ok(Nearest { tri, foot: f.foot, dist, feature: f.feature, facing: true })
            }
            _ => nearest(self.surface, q)?.ok_or(BAD),
        }
    }

    /// The nearest triangle that faces as the piece does. In a thin wall the other side may be nearer, but
    /// it is not where the place went. If there is none within sixteen times its edge, that side is gone.
    fn nearest(&self, q: V, side: Side, around: &Around, guess: [u64; 2]) -> Result<Near> {
        self.facing(q, self.closest(q, around, guess)?, side)
    }
    /// The same when the nearest triangle of all is known.
    fn facing(&self, q: V, first: Nearest, side: Side) -> Result<Near> {
        let h = facing_from(first, self.surface, self.bvh, q, side.normal, 16. * side.edge)?;
        Ok((q, h.tri, if h.facing { h.dist } else { self.size }, h.foot))
    }

    /// Bounds how far a piece with these corners is from the surface where the surface is nearly flat;
    /// `None` where it is not.
    ///
    /// Let `r` hold the piece, seen from the foot of its first corner. If all triangles of the surface within
    /// `2 r` of that foot face within 60 degrees of one direction, `up`, then the sheet through the foot lies
    /// over the whole disc of radius `r`, except where it ends. A collapse moves no boundary, so where the
    /// surface ends the input ends too; if the input faces within 60 degrees of `up` there as well, then no
    /// place of the piece lies beyond that end. So some place of the surface is straight above or below every
    /// place of the piece, no further than the heights of both.
    ///
    /// Where it is more than `most` and `enough`, it is of no use to the caller and not looked for any further.
    fn flat(
        &self,
        [a, b, c]: [Near; 3],
        edge: f64,
        most: f64,
        enough: f64,
        around: Option<&Around>,
    ) -> Result<Option<f64>> {
        let of = |t: u64| self.normals.get(t as usize).copied().ok_or(BAD);
        let mut up = None;
        for t in [a.1, b.1, c.1] {
            up = if up.is_none() { of(t)? } else { up };
        }
        let Some((up, _)) = up else { return Ok(None) };
        let reach = 2. * (edge + most);
        let failed = |code| MeshOpError::Op { code };
        let mut ends = false;
        // The heights of the surface over the foot and of the piece.
        let (mut surface, mut piece) = (0., 0.);
        for q in [a.0, b.0, c.0] {
            let height = dot(sub(q, a.3), up).abs();
            piece = if height > piece { height } else { piece };
        }
        let all;
        let among = match around.filter(|w| w.holds(a.3, reach)) {
            Some(w) => &w.list,
            None => {
                all = self.bvh.sphere(a.3, reach).map_err(|e| failed(e.code()))?;
                &all
            }
        };
        for t in self.bvh.sphere_among(among, a.3, reach).map_err(|e| failed(e.code()))? {
            for (p, q, one) in self.boundary.get(t as usize).into_iter().flatten() {
                let foot = closest_on_triangle(a.3, *p, *q, *q).map_err(|e| failed(e.code()))?;
                if foot.dist2 <= reach * reach {
                    if !one {
                        return Ok(None);
                    }
                    ends = true;
                }
            }
            // All of a thin triangle is as near to its neighbours as it is wide.
            let Some((n, p)) = of(t)? else { continue };
            let cosine = dot(n, up);
            if cosine < 0.5 {
                return Ok(None);
            }
            let height = (dot(sub(p, a.3), n).abs() + reach * norm(cross(n, up))?) / cosine;
            surface = if height > surface { height } else { surface };
            if surface + piece + THIN - most > enough {
                return Ok(None);
            }
        }
        if ends {
            let (input, bvh) = self.input;
            for t in bvh.sphere(a.0, reach).map_err(|e| failed(e.code()))? {
                if normal(input, t)?.is_some_and(|(n, _)| dot(n, up) < 0.5) {
                    return Ok(None);
                }
            }
        }
        Ok(Some(surface + piece + THIN))
    }
}

/// How far the surface of two triangles can be from a segment of length `edge` between them.
///
/// If they share an edge and are a convex quadrilateral when laid flat, the segment and the way over the
/// shared edge make a triangle whose angles at the ends add up to the angle `f` between the normals; its
/// height is at most half of `edge` times `tan(f / 2)`. Otherwise it is `edge`.
fn bend(mesh: &fid_geo_types::Mesh, s: u64, t: u64, edge: f64) -> Result<f64> {
    let (a, b) = (mesh.triangle(s).ok_or(BAD)?, mesh.triangle(t).ok_or(BAD)?);
    let at = |v: u64| mesh.vertex(v).ok_or(BAD);
    let shared: Vec<u64> = a.into_iter().filter(|v| b.contains(v)).collect();
    let &[e, f] = shared.as_slice() else { return Ok(edge) };
    let Some(p) = a.into_iter().find(|v| !shared.contains(v)) else { return Ok(edge) };
    let Some(q) = b.into_iter().find(|v| !shared.contains(v)) else { return Ok(edge) };
    let (e, f, p, q) = (at(e)?, at(f)?, at(p)?, at(q)?);
    // Both turned so that they agree when the surface is flat.
    let (m, n) = (cross(sub(f, e), sub(p, e)), cross(sub(q, e), sub(f, e)));
    let (lm, ln) = (norm(m)?, norm(n)?);
    if !(lm > 0. && ln > 0.) {
        return Ok(edge);
    }
    let (m, n) = (scale(m, 1. / lm), scale(n, 1. / ln));
    let mean = add(m, n);
    let cosine = dot(m, n);
    let turn = |x: V, y: V, z: V| dot(cross(sub(y, x), sub(z, y)), mean);
    // The corners e and f of the quadrilateral p e q f.
    if cosine <= 0. || turn(p, e, q) * turn(q, f, p) <= 0. || turn(p, e, q) * turn(e, q, f) <= 0. {
        return Ok(edge);
    }
    Ok(edge * norm(cross(m, n))? / (2. * (1. + cosine)))
}

/// Bounds how far any place of a triangle is from the surface, piece by piece, and gives `hit` a surface
/// triangle near the piece, the bound and the longest edge of the piece.
///
/// Let `d` be the largest distance of a corner of the piece. The feet of its corners span a flat triangle
/// that is nowhere further than `d` from the piece. If they lie on one surface triangle, it is part of the
/// surface; if they lie on two, every place of it is on a segment between the two ([`bend`]).
fn surface_distance(
    target: &Target<'_, '_>,
    side: Side,
    p: [Near; 3],
    halvings: u32,
    around: Option<&Around>,
    hit: &mut dyn FnMut(u64, f64, f64),
) -> Result<()> {
    // One long triangle can have hundreds of pieces, each near a great part of the surface.
    (target.poll)()?;
    let [a, b, c] = p;
    let mut most = 0.;
    let mut edge = 0.;
    for (x, y) in [(a, b), (b, c), (c, a)] {
        let len = norm(sub(x.0, y.0))?;
        edge = if len > edge { len } else { edge };
        most = if x.2 > most { x.2 } else { most };
    }
    let mut on = vec![a.1, b.1, c.1];
    on.sort_unstable();
    on.dedup();
    let surface = target.surface;
    let loose = match on.as_slice() {
        [_] => 0.,
        // The feet can be `2 d` further apart than the corners.
        &[s, t] => bend(surface.mesh(), s, t, edge + 2. * most)?,
        _ => edge,
    };
    // No place of the piece is further from a corner than its longest edge.
    let loose = if loose < edge { loose } else { edge };
    let apart = on.len() > 1 && loose >= edge;
    // Looseness beyond this is halved. Then it does not matter what the bound would have been.
    let half = if 0.5 * most > LOOSE { 0.5 * most } else { LOOSE };
    let halved = halvings > 0 && loose > half;
    let enough = if halved { half } else { f64::INFINITY };
    // What the pieces of this one look at, too: they are half as large and at most half an edge further away.
    let own = if halved { Some(target.near(a.0, 5. * edge + 3. * most, around)?) } else { None };
    let around = own.as_ref().or(around);
    let loose = match if apart { target.flat(p, edge, most, enough, around)? } else { None } {
        Some(whole) if whole < most + loose => whole - most,
        _ => loose,
    };
    if let Some(own) = own.as_ref().filter(|_| loose > half) {
        let mid = |x: Near, y: Near| target.nearest(scale(add(x.0, y.0), 0.5), side, own, [x.1, y.1]);
        let (ab, bc, ca) = (mid(a, b)?, mid(b, c)?, mid(c, a)?);
        for piece in [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]] {
            surface_distance(target, side, piece, halvings - 1, Some(own), hit)?;
        }
        return Ok(());
    }
    for t in on {
        hit(t, most + loose, edge);
    }
    Ok(())
}

// ------------------------------------------------------------------ refine

/// `mesh.refine@1`: no edge longer than `max_edge` metres. `selection` flags triangles.
pub fn refine(
    input: VerifiedMeshView<'_>,
    max_edge: f64,
    selection: Option<(&[bool], Digest)>,
) -> Result<MeshOpOutput> {
    if !(max_edge.is_finite() && max_edge > 0.) {
        return Err(BAD);
    }
    let mesh = input.mesh();
    let mut points = vertices(mesh)?;
    let mut rows: Vec<usize> = (0..points.len()).collect();
    if selection.is_some_and(|(s, _)| s.len() as u64 != mesh.triangle_count()) {
        return Err(STALE);
    }
    let picked = |i: u64| selection.is_none_or(|(s, _)| s.get(i as usize) == Some(&true));
    let mut triangles: Vec<(Tri, u64)> = mesh.triangles().zip(0..).collect();
    let limit = max_edge * max_edge;
    loop {
        input.poll()?;
        // Every side longer than the limit of a selected triangle: (edge, triangle).
        let square = |e: [u64; 2]| {
            let d = sub(points[e[0] as usize], points[e[1] as usize]);
            dot(d, d)
        };
        let mut wanted: Vec<[u64; 2]> = Vec::new();
        for (t, source) in &triangles {
            if picked(*source) {
                wanted.extend(sides_of(*t).into_iter().filter(|&e| square(e) > limit));
            }
        }
        if wanted.is_empty() {
            break;
        }
        wanted.sort_unstable();
        wanted.dedup();
        // The longest wanted side of each triangle; an edge is halved when no triangle at it has a
        // longer one.
        let longest = |t: Tri| {
            sides_of(t)
                .into_iter()
                .filter(|e| wanted.binary_search(e).is_ok())
                .max_by(|a, b| square(*a).total_cmp(&square(*b)).then(b.cmp(a)))
        };
        let mut blocked = vec![false; wanted.len()];
        for (n, (t, _)) in triangles.iter().enumerate() {
            if n.is_multiple_of(65536) {
                input.poll()?;
            }
            let top = longest(*t);
            for e in sides_of(*t) {
                if let (true, Ok(i)) = (Some(e) != top, wanted.binary_search(&e)) {
                    blocked[i] = true;
                }
            }
        }
        let mut middle = vec![u64::MAX; wanted.len()];
        for (i, e) in wanted.iter().enumerate().filter(|(i, _)| !blocked[*i]) {
            middle[i] = points.len() as u64;
            points.push(scale(add(points[e[0] as usize], points[e[1] as usize]), 0.5));
            rows.push(rows[e[0] as usize]);
        }
        let mut next = Vec::with_capacity(triangles.len() * 2);
        for (n, &(t, source)) in triangles.iter().enumerate() {
            if n.is_multiple_of(65536) {
                input.poll()?;
            }
            let cut = (0..3).find_map(|k| {
                let i = wanted.binary_search(&edge(t[k], t[(k + 1) % 3])).ok()?;
                (middle[i] != u64::MAX).then_some((k, middle[i]))
            });
            match cut {
                Some((k, m)) => {
                    let [a, b, c] = [t[k], t[(k + 1) % 3], t[(k + 2) % 3]];
                    next.extend([([a, m, c], source), ([m, b, c], source)]);
                }
                None => next.push((t, source)),
            }
        }
        if next.len() > MAX_TRIANGLES {
            return Err(MeshOpError::LimitExceeded);
        }
        triangles = next;
    }
    let triangles = triangles.into_iter().map(|(t, s)| (t, s, None)).collect();
    let shape = Shape { points, rows, triangles, lost: Lost::default() };
    let params = Params::Refine { max_edge, selection: selection.map(|(_, d)| d) };
    Registered::new(RefineOp(&shape))?.run(&[input], &params)
}

fn sides_of([a, b, c]: Tri) -> [[u64; 2]; 3] {
    [edge(a, b), edge(b, c), edge(c, a)]
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::MeshView;
    use fid_geo_types::{FrameRef, Mesh};

    /// Numbers from 0 to 1 (SplitMix64).
    struct Dice(u64);
    impl Dice {
        fn next(&mut self) -> f64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            (z ^ (z >> 31)) as f64 / 18_446_744_073_709_551_616.
        }
    }
    /// A noisy, wavy sheet of n x n places, 0.1 mm apart.
    fn sheet(n: u64, dice: &mut Dice) -> Mesh {
        let z = |i: u64| 2e-4 * (i % n) as f64 / n as f64 * (i / n) as f64 / n as f64;
        let points: Vec<V> =
            (0..n * n).map(|i| [(i % n) as f64 * 1e-4, (i / n) as f64 * 1e-4, z(i) + 5e-6 * dice.next()]).collect();
        let cell = |a: u64| [[a, a + 1, a + n + 1], [a, a + n + 1, a + n]];
        let triangles: Vec<Tri> = (0..n * (n - 1)).filter(|a| a % n + 1 < n).flat_map(cell).collect();
        Mesh::from_points(FrameRef::from_bytes([1; 16]), &points, &triangles).unwrap()
    }

    /// The short list gives the triangle, the foot and the distance that the whole surface gives, to the bit.
    #[test]
    fn the_nearest_triangle_does_not_depend_on_the_list() {
        let mut dice = Dice(4);
        let mesh = sheet(24, &mut dice);
        let view = MeshView::unflagged(&mesh);
        let (thinned, _) = thin(view.verified(&view.digest()).unwrap(), None, Some(1e-5), None, 1).unwrap();
        for surface in [&mesh, thinned.mesh()] {
            let ids: Vec<u64> = (0..surface.triangle_count()).collect();
            let bvh = PrimitiveBvh::build(surface, &ids, 1).unwrap();
            let on = MeshTarget::new(surface, &bvh).unwrap();
            let target = Target::new(&on, &bvh, (&mesh, &bvh), &|| Ok(())).unwrap();
            for _ in 0..4000 {
                let near =
                    target.near([0., 0., 0.].map(|x| x + 2.4e-3 * dice.next()), 1e-3 * dice.next(), None).unwrap();
                // Places outside the list's reach too, and ones that have two triangles equally near.
                let mut q: V = std::array::from_fn(|k| near.at[k] + 1.2 * near.reach * (dice.next() - 0.5));
                if dice.next() < 0.3 {
                    q = surface.vertex((dice.next() * surface.vertex_count() as f64) as u64).unwrap();
                }
                let guess = [0, 1].map(|_| (dice.next() * ids.len() as f64) as u64);
                assert_eq!(target.closest(q, &near, guess).unwrap(), nearest(&on, q).unwrap().unwrap());
            }
        }
    }

    /// Far from the origin the coordinates are rounded to more than the margin near it.
    #[test]
    fn far_from_the_origin_no_nearer_triangle_is_passed_over() {
        let mut dice = Dice(11);
        for away in [0., 1e5, 1e6, 1e7] {
            for _ in 0..200_000 {
                let mut place = |size: f64| -> V { std::array::from_fn(|_| away + size * (dice.next() - 0.5)) };
                let (corners, q) = ([place(1e-2), place(1e-2), place(1e-2)], place(2e-2));
                let foot = closest_on_triangle(q, corners[0], corners[1], corners[2]).unwrap();
                assert!(!beyond(&walls(corners).unwrap(), q, root(foot.dist2).unwrap()), "{away} {corners:?} {q:?}");
            }
        }
    }

    /// The whole measurement of a mesh is given up soon after the caller says so, not after a block of it.
    #[test]
    fn a_cancel_is_heard_within_one_block() {
        use std::sync::atomic::{AtomicU64, Ordering};
        let mesh = sheet(16, &mut Dice(3));
        assert!((mesh.triangle_count() as usize) < BLOCK);
        let asked = AtomicU64::new(0);
        let run = |limit: u64| {
            asked.store(0, Ordering::Relaxed);
            let cancelled = || asked.fetch_add(1, Ordering::Relaxed) >= limit;
            let view = MeshView::unflagged(&mesh).asking(&cancelled);
            thin(view.verified(&view.digest()).unwrap(), None, Some(1e-5), None, 1).map(|_| ())
        };
        run(u64::MAX).unwrap();
        let all = asked.load(Ordering::Relaxed);
        assert!(all > mesh.triangle_count(), "{all}");
        assert!(run(all - 10).is_err());
        assert_eq!(asked.load(Ordering::Relaxed), all - 9);
    }

    #[test]
    fn the_number_of_threads_changes_nothing() {
        let mesh = sheet(60, &mut Dice(9));
        let view = MeshView::unflagged(&mesh);
        let run = |threads| {
            let (out, report) = thin(view.verified(&view.digest()).unwrap(), None, Some(1e-5), None, threads).unwrap();
            format!("{out:?} {report:?}")
        };
        let one = run(1);
        assert!([2, 3, 8].into_iter().all(|threads| run(threads) == one));
    }
}
