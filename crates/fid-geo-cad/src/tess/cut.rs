//! Cutting a periodic face open into one polygon of its chart (GEO.CAD.TESS.FACE rule 3).
//!
//! The loops of a face need not close in the chart (a band between two circles, a ball cut by
//! a plane round its pole), and loops that close need not enclose the face (a torus with a
//! window, a ball less a cap beside its poles). Then no chart polygon bounds the face, and it is
//! cut:
//!
//! 1. **Nodes** are the loops and every pole or apex that lies inside the face and is on no
//!    loop. All loops run with the material on their left (reversed first on a `Reversed` face).
//! 2. **Candidate cuts** are straight chart segments between points of two nodes, and on a
//!    torus with windows only also from a loop to a copy of itself: for each loop point the
//!    nearest point of each node, in the nearest copy and in each one next to it. A cut to a pole
//!    keeps its `u`. They are tried in order of their length in the metric of rule 4 (then by
//!    their point numbers), those from about [`CUT_STARTS`] of the points first.
//! 3. **A cut is taken** when it leaves both ends into the material, meets no loop and no cut
//!    before it in any copy, its middle is [`TrimClass::Inside`], and it joins two nodes that no
//!    cut has joined yet. A loop that winds nothing leaves a torus two handles: there, cuts
//!    between joined nodes are taken too when the closed path they make winds round the
//!    surface, until two that are independent have been taken.
//!    **Windows** (loops that wind nothing, with the face around them and a hole inside) need no cut: they are only in
//!    the way of the others, and become holes of the polygon, moved into the copy that it holds.
//!    On a torus with windows only, one of them is a node, each of the first [`BASES`] in turn. The
//!    cut between two poles runs in the middle of the widest range of `u` without a window. Where
//!    no cuts are found like this, all loops are nodes.
//! 4. **The polygon** is walked along the loops, turning into every cut and coming back on its
//!    other side; at a pole it moves one period along the pole's line. A cut's points therefore occur
//!    twice, in two copies.
//!
//! Every step of the walk must be taken once and the walk must close without winding;
//! otherwise, or when no cut can be found, the face is refused with [`FaceFailReason::Cut`]. The
//! checks of rule 8 then hold for the mesh like for any other face.
//!
//! Orientation decisions use the exact predicates on chart points moved by whole periods in
//! binary64; a wrong one can only cross something, which the triangulation refuses.

use core::cmp::Ordering;

use super::edge::angle;
use super::face::{
    abs, dot3, metric_at, norm3, round_k, seed_grid, spend, sub3, unit_normal, uv_box, BPt, FaceMeshParams, Fail, Poly,
    JOIN_REL,
};
use super::predicates::orient;
use crate::topo::pcurve::{hypot, larger, Surf};
use crate::topo::trim::{classify_uv, TrimClass, TrimIndex};
use fid_geo_nurbs::{AnalyticSurface, Placement, Sphere};
use std::collections::BTreeMap;

/// Points from which cuts are tried first.
const CUT_STARTS: usize = 128;

/// Windows of a torus that are tried as its only node.
const BASES: usize = 4;

/// The node of a window that is left aside.
const ASIDE: usize = usize::MAX;

/// Points a cut is divided into, at most.
const MAX_CUT_POINTS: usize = 4096;

/// The chart a face is meshed in.
#[derive(Clone, Copy)]
pub(super) struct Chart<'a> {
    /// The surface with the chart.
    pub s: Surf<'a>,
    /// The face's own surface when `s` is the same sphere about another axis.
    pub own: Option<Surf<'a>>,
}

impl Chart<'_> {
    /// A point of the chart in the face's own.
    pub fn own_uv(&self, uv: [f64; 2]) -> Result<[f64; 2], Fail> {
        match self.own {
            None => Ok(uv),
            Some(own) => invert(own, self.s.point(uv).map_err(|_| Fail::SurfaceEval)?),
        }
    }
}

fn invert(s: Surf<'_>, p: [f64; 3]) -> Result<[f64; 2], Fail> {
    match s {
        Surf::A(a) => a.invert(p).map(|f| [f.u, f.v]).map_err(|_| Fail::SurfaceEval),
        Surf::N(_) => Err(Fail::SurfaceEval),
    }
}

/// The other axes a sphere is tried about, each with a direction at right angles, in its own frame.
const AXES: [([f64; 3], [f64; 3]); 12] = [
    ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
    ([1.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
    ([1.0, -1.0, 0.0], [0.0, 0.0, 1.0]),
    ([1.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
    ([1.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
    ([0.0, 1.0, 1.0], [1.0, 0.0, 0.0]),
    ([0.0, 1.0, -1.0], [1.0, 0.0, 0.0]),
    ([1.0, 1.0, 1.0], [1.0, -1.0, 0.0]),
    ([1.0, 1.0, -1.0], [1.0, -1.0, 0.0]),
    ([1.0, -1.0, 1.0], [1.0, 1.0, 0.0]),
    ([-1.0, 1.0, 1.0], [1.0, 1.0, 0.0]),
];

/// The sphere `s` about that one of [`AXES`] whose poles keep farthest from the segments
/// `chords` (the first of equals); `None` for another surface.
pub(super) fn turned(s: Surf<'_>, chords: &[[[f64; 3]; 2]]) -> Option<AnalyticSurface> {
    let Surf::A(AnalyticSurface::Sphere(ball)) = s else { return None };
    let (pl, r) = (ball.placement(), ball.radius());
    let world = |l: [f64; 3]| -> Option<[f64; 3]> {
        let (x, y, z) = (pl.ref_dir(), pl.y_dir(), pl.axis());
        let w: [f64; 3] = core::array::from_fn(|i| (l[0] * x[i] + l[1] * y[i]) + l[2] * z[i]);
        let n = norm3(w)?;
        Some(w.map(|c| c / n))
    };
    let mut best: Option<(f64, [f64; 3], [f64; 3])> = None;
    for (axis, side) in AXES {
        let (axis, side) = (world(axis)?, world(side)?);
        let mut room = f64::INFINITY;
        for sign in [1.0, -1.0] {
            let pole = core::array::from_fn(|i| pl.origin()[i] + sign * r * axis[i]);
            for [a, b] in chords {
                let d = chord_distance(pole, *a, *b);
                if d < room {
                    room = d;
                }
            }
        }
        if best.is_none_or(|(x, ..)| x < room) {
            best = Some((room, axis, side));
        }
    }
    let (_, axis, side) = best?;
    let at = Placement::new(pl.origin(), axis, side).ok()?;
    Sphere::new(at, r).ok().map(AnalyticSurface::Sphere)
}

/// Writes loops into the chart `s` from their points; a point repeated along a pole's line of the
/// old chart is one point.
pub(super) fn rewrite(s: Surf<'_>, loops: &mut [(Poly, [i64; 2])], points: &[[f64; 3]]) -> Result<(), Fail> {
    let per = s.periods()[0].ok_or(Fail::Cut)?;
    for ((poly, kinds), wind) in loops.iter_mut() {
        let (mut out, mut out_kinds): Poly = (Vec::with_capacity(poly.len()), Vec::with_capacity(poly.len()));
        let near = |u: f64, to: f64| u + ((to - u) / per + 0.5).floor() * per;
        for (b, &kind) in poly.iter().zip(kinds.iter()) {
            let last = out.last().copied();
            if last.is_some_and(|l: BPt| l.ix == b.ix) {
                continue;
            }
            let p = usize::try_from(b.ix).ok().and_then(|i| points.get(i)).ok_or(Fail::Mismatch)?;
            let mut uv = invert(s, *p)?;
            if let Some(l) = last {
                uv[0] = near(uv[0], l.uv[0]);
            }
            out.push(BPt { uv, ..*b });
            out_kinds.push(kind);
        }
        while out.len() > 1 && out.first().map(|b| b.ix) == out.last().map(|b| b.ix) {
            out.pop();
            if let (Some(k), Some(first)) = (out_kinds.pop(), out_kinds.first_mut()) {
                *first = k;
            }
        }
        let (Some(first), Some(last)) = (out.first(), out.last()) else { return Err(Fail::Cut) };
        *wind = [round_k((near(first.uv[0], last.uv[0]) - first.uv[0]) / per).ok_or(Fail::Cut)?, 0];
        *poly = out;
        *kinds = out_kinds;
    }
    Ok(())
}

/// A face to cut open.
#[derive(Clone, Copy)]
pub(super) struct Job<'a> {
    pub chart: Chart<'a>,
    pub trim: &'a TrimIndex,
    pub reversed: bool,
    /// Number of the first new point.
    pub first_new: u64,
    pub params: &'a FaceMeshParams,
}

impl Job<'_> {
    fn classify(&self, uv: [f64; 2]) -> Result<TrimClass, Fail> {
        let [u, v] = self.chart.own_uv(uv)?;
        classify_uv(self.trim, u, v, self.params.trim_tol_m).map_err(Fail::Trim)
    }
}

/// A step of the walk: a point and the periods it is moved by.
#[derive(Clone, Copy, PartialEq, Eq)]
struct At {
    p: usize,
    k: [i64; 2],
}

/// A point to go to, and the end of the cut that leads there.
type Way = (At, Option<usize>);

#[derive(Clone, Copy)]
struct CutLine {
    /// From point `a` to point `b` moved by `k`.
    a: usize,
    b: usize,
    k: [i64; 2],
}

/// The vertices of the walk, the segments and cuts between them.
struct Net<'a> {
    job: Job<'a>,
    metric: [f64; 2],
    per: [Option<f64>; 2],
    pts: Vec<BPt>,
    /// Node of each point.
    node: Vec<usize>,
    /// The loop point after and before each point, with the periods to get there (none at a pole).
    next: Vec<Option<At>>,
    prev: Vec<Option<At>>,
    /// Whether the segment to the next point is a TESS.EDGE segment.
    kind: Vec<bool>,
    /// At a pole: the sign of the outward direction in v.
    pole: Vec<Option<bool>>,
    cuts: Vec<CutLine>,
}

fn add(a: [i64; 2], b: [i64; 2]) -> [i64; 2] {
    [a[0] + b[0], a[1] + b[1]]
}

fn neg(a: [i64; 2]) -> [i64; 2] {
    [0 - a[0], 0 - a[1]]
}

/// Whether the open segments `a b` and `c d` meet, or an end of one lies on the other. Common ends
/// do not count.
fn meet(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> Option<bool> {
    let shared = |x: [f64; 2]| x == a || x == b;
    let (s1, s2) = (orient(a, b, c)?, orient(a, b, d)?);
    let (s3, s4) = (orient(c, d, a)?, orient(c, d, b)?);
    if shared(c) || shared(d) {
        // They leave a common end: an overlap only when collinear and to the same side.
        if s1 != Ordering::Equal || s2 != Ordering::Equal {
            return Some(false);
        }
        let (o, p) = if shared(c) { (c, d) } else { (d, c) };
        let q = if o == a { b } else { a };
        return Some((p[0] - o[0]) * (q[0] - o[0]) + (p[1] - o[1]) * (q[1] - o[1]) > 0.0);
    }
    if s1 == Ordering::Equal && s2 == Ordering::Equal {
        let on = |i: usize| {
            let (x, y) = if a[i] < b[i] { (a[i], b[i]) } else { (b[i], a[i]) };
            let (z, w) = if c[i] < d[i] { (c[i], d[i]) } else { (d[i], c[i]) };
            x <= w && z <= y
        };
        return Some(on(0) && on(1));
    }
    let apart = |x: Ordering, y: Ordering| x == y && x != Ordering::Equal;
    Some(!(apart(s1, s2) || apart(s3, s4)))
}

impl Net<'_> {
    fn uv(&self, at: At) -> Option<[f64; 2]> {
        let b = self.pts.get(at.p)?;
        Some(core::array::from_fn(|i| match self.per[i] {
            Some(p) if at.k[i] != 0 => b.uv[i] + at.k[i] as f64 * p,
            _ => b.uv[i],
        }))
    }

    /// Length in the metric.
    fn len(&self, a: [f64; 2], b: [f64; 2]) -> f64 {
        let d = [(b[0] - a[0]) * self.metric[0], (b[1] - a[1]) * self.metric[1]];
        hypot(d[0], d[1]).unwrap_or(f64::INFINITY)
    }

    /// Whether the direction from point `p` to `to` lies between the loop's next segment and its
    /// previous one, on the material side.
    fn enters(&self, p: usize, to: [f64; 2]) -> Option<bool> {
        let (Some(n), Some(b)) = (*self.next.get(p)?, *self.prev.get(p)?) else {
            return Some(true);
        };
        let (o, n, b) = (self.uv(At { p, k: [0, 0] })?, self.uv(n)?, self.uv(b)?);
        let along = |x: [f64; 2], y: [f64; 2]| (x[0] - o[0]) * (y[0] - o[0]) + (x[1] - o[1]) * (y[1] - o[1]) > 0.0;
        if orient(o, n, b)? == Ordering::Equal && along(n, b) {
            // The end of a slit: every way but back along it.
            return Some(orient(o, n, to)? != Ordering::Equal || !along(n, to));
        }
        let after_next = orient(o, n, to)? == Ordering::Greater;
        let before_back = orient(o, b, to)? == Ordering::Less;
        Some(if orient(o, n, b)? == Ordering::Less { after_next || before_back } else { after_next && before_back })
    }

    /// Whether the cut meets a loop segment or another cut in any copy.
    fn blocked(&self, c: CutLine, work: &mut u64) -> Result<bool, Fail> {
        let zero = [0, 0];
        let ends = (self.uv(At { p: c.a, k: zero }), self.uv(At { p: c.b, k: c.k }));
        let (Some(a), Some(b)) = ends else {
            return Err(Fail::Cut);
        };
        let segs = (0..self.pts.len())
            .filter_map(|p| self.next.get(p).copied().flatten().map(|n| (p, n)))
            .chain(self.cuts.iter().map(|x| (x.a, At { p: x.b, k: x.k })));
        for (p, n) in segs {
            let (Some(x), Some(y)) = (self.uv(At { p, k: zero }), self.uv(n)) else {
                return Err(Fail::Cut);
            };
            // The copies whose boxes can touch.
            let mut span = [(0i64, 0i64); 2];
            for i in 0..2 {
                if let Some(per) = self.per[i] {
                    let (lo, hi) = if a[i] < b[i] { (a[i], b[i]) } else { (b[i], a[i]) };
                    let (sl, sh) = if x[i] < y[i] { (x[i], y[i]) } else { (y[i], x[i]) };
                    span[i] = (((lo - sh) / per).floor() as i64, ((hi - sl) / per).ceil() as i64);
                }
            }
            for ku in span[0].0..=span[0].1 {
                for kv in span[1].0..=span[1].1 {
                    spend(work, 1, self.job.params.max_work)?;
                    let k = [ku, kv];
                    let ends = (self.uv(At { p, k }), self.uv(At { p: n.p, k: add(n.k, k) }));
                    let (Some(x), Some(y)) = ends else {
                        return Err(Fail::Cut);
                    };
                    if meet(a, b, x, y).ok_or(Fail::Cut)? {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    /// The nearest copy of `q` to `p` in the periodic directions.
    fn nearest(&self, p: [f64; 2], q: [f64; 2]) -> [i64; 2] {
        core::array::from_fn(|i| match self.per[i] {
            Some(per) => ((p[i] - q[i]) / per + 0.5).floor() as i64,
            None => 0,
        })
    }

    /// The candidate cuts with their lengths, shortest first, from every `stride`-th point.
    /// `handles`: also from a loop to its own copies.
    fn candidates(
        &self,
        nodes: usize,
        handles: bool,
        stride: usize,
        work: &mut u64,
    ) -> Result<Vec<(f64, CutLine)>, Fail> {
        let steps = |i: usize| {
            if self.per[i].is_some() {
                -1..=1i64
            } else {
                0..=0
            }
        };
        let mut out: Vec<(f64, CutLine)> = Vec::new();
        for (a, pa) in self.pts.iter().enumerate() {
            let node = self.node.get(a).copied().ok_or(Fail::Cut)?;
            let from_pole = self.pole.get(a).copied().flatten().is_some();
            if node == ASIDE || (!from_pole && a % stride != 0) {
                continue;
            }
            // The best per node and copy next to the nearest one.
            let mut best: Vec<Option<(f64, CutLine)>> = vec![None; 9 * nodes];
            for (b, pb) in self.pts.iter().enumerate() {
                spend(work, 1, self.job.params.max_work)?;
                let nb = self.node.get(b).copied().ok_or(Fail::Cut)?;
                let to_pole = self.pole.get(b).copied().flatten().is_some();
                if nb == ASIDE || (from_pole && !to_pole) || (nb == node && (!handles || to_pole)) {
                    continue;
                }
                if to_pole {
                    let c = CutLine { a, b, k: [0, 0] };
                    *best.get_mut(9 * nb).ok_or(Fail::Cut)? = Some((self.len(pa.uv, [pa.uv[0], pb.uv[1]]), c));
                    continue;
                }
                let near = if nb == node { [0, 0] } else { self.nearest(pa.uv, pb.uv) };
                for (iu, du) in steps(0).enumerate() {
                    for (iv, dv) in steps(1).enumerate() {
                        let k = add(near, [du, dv]);
                        if nb == node && k == [0, 0] {
                            continue;
                        }
                        let l = self.len(pa.uv, self.uv(At { p: b, k }).ok_or(Fail::Cut)?);
                        let slot = best.get_mut(9 * nb + 3 * iv + iu).ok_or(Fail::Cut)?;
                        if slot.map_or(true, |(x, _)| l < x) {
                            *slot = Some((l, CutLine { a, b, k }));
                        }
                    }
                }
            }
            out.extend(best.into_iter().flatten());
        }
        out.sort_by(|x, y| x.0.total_cmp(&y.0).then((x.1.a, x.1.b, x.1.k).cmp(&(y.1.a, y.1.b, y.1.k))));
        Ok(out)
    }

    /// Adds a pole's point with the `u` of the cut that reaches it.
    fn land(&mut self, c: CutLine) -> Option<CutLine> {
        if self.pole.get(c.b).copied().flatten().is_none() {
            return Some(c);
        }
        let u = self.pts.get(c.a)?.uv[0];
        let mut p = *self.pts.get(c.b)?;
        p.uv[0] = u;
        let b = self.pts.len();
        self.pts.push(p);
        self.node.push(*self.node.get(c.b)?);
        self.next.push(None);
        self.prev.push(None);
        self.kind.push(false);
        self.pole.push(self.pole.get(c.b).copied()?);
        Some(CutLine { a: c.a, b, k: [0, 0] })
    }

    /// Drops the points from `n` on.
    fn truncate(&mut self, n: usize) {
        self.pts.truncate(n);
        self.node.truncate(n);
        self.next.truncate(n);
        self.prev.truncate(n);
        self.kind.truncate(n);
        self.pole.truncate(n);
    }

    /// Chooses the cuts (module docs).
    fn choose(&mut self, nodes: usize, handles: bool, stride: usize, work: &mut u64) -> Result<(), Fail> {
        let list = self.candidates(nodes, handles, stride, work)?;
        // Each node's group and its copy relative to the group's.
        let mut group: Vec<(usize, [i64; 2])> = (0..nodes).map(|n| (n, [0, 0])).collect();
        let mut joined = 1usize;
        let mut round: Option<[i64; 2]> = None;
        let mut open = if handles { 2 } else { 0 };
        for (_, c) in list {
            if joined == nodes && open == 0 {
                return Ok(());
            }
            let (Some(&na), Some(&nb)) = (self.node.get(c.a), self.node.get(c.b)) else {
                return Err(Fail::Cut);
            };
            let (Some(&(ga, ka)), Some(&(gb, kb))) = (group.get(na), group.get(nb)) else {
                return Err(Fail::Cut);
            };
            // The copy of `b`'s node that this cut would put next to `a`'s.
            let kb_new = add(ka, c.k);
            let turn = add(kb_new, neg(kb));
            let handle = ga == gb;
            if handle {
                let new = match round {
                    None => turn != [0, 0],
                    Some(r) => r[0] * turn[1] - r[1] * turn[0] != 0,
                };
                if open == 0 || !new {
                    continue;
                }
            }
            let ends = (self.pts.get(c.a).map(|p| p.uv), self.uv(At { p: c.b, k: c.k }));
            let (Some(a), Some(mut b)) = ends else {
                return Err(Fail::Cut);
            };
            if self.pole.get(c.b).copied().flatten().is_some() {
                b[0] = a[0];
            }
            let a_back = self.uv(At { p: c.a, k: neg(c.k) }).ok_or(Fail::Cut)?;
            let inwards = self.enters(c.a, b).ok_or(Fail::Cut)? && self.enters(c.b, a_back).ok_or(Fail::Cut)?;
            if !inwards {
                continue;
            }
            let mark = self.pts.len();
            let line = self.land(c).ok_or(Fail::Cut)?;
            let mid = [a[0] * 0.5 + b[0] * 0.5, a[1] * 0.5 + b[1] * 0.5];
            let inside = matches!(self.job.classify(mid)?, TrimClass::Inside);
            if !inside || self.blocked(line, work)? {
                self.truncate(mark);
                continue;
            }
            self.cuts.push(line);
            if handle {
                open -= 1;
                round = Some(turn);
            } else {
                // The whole group of `b` moves over.
                for g in group.iter_mut() {
                    if g.0 == gb {
                        *g = (ga, add(g.1, turn));
                    }
                }
                joined += 1;
            }
        }
        if joined == nodes && open == 0 {
            Ok(())
        } else {
            Err(Fail::Cut)
        }
    }

    /// The way on from `at`, reached from `from`: along the loop or a cut. `None`: a pole's end.
    fn onward(&self, at: usize, from: [f64; 2]) -> Option<(At, Option<usize>)> {
        // Directions out of `at`, as points relative to its own copy 0.
        let o = self.uv(At { p: at, k: [0, 0] })?;
        let mut ways: Vec<(At, Option<usize>)> = Vec::new();
        if let Some(n) = self.next.get(at).copied().flatten() {
            ways.push((n, None));
        }
        for (i, c) in self.cuts.iter().enumerate() {
            if c.a == at {
                ways.push((At { p: c.b, k: c.k }, Some(2 * i)));
            }
            if c.b == at {
                ways.push((At { p: c.a, k: neg(c.k) }, Some(2 * i + 1)));
            }
        }
        // Clockwise from the way back, the first way on.
        let turn = |x: [f64; 2]| -> Option<u8> {
            Some(match orient(o, from, x)? {
                Ordering::Less => 0,
                Ordering::Greater => 2,
                Ordering::Equal => {
                    let ahead = (x[0] - o[0]) * (from[0] - o[0]) + (x[1] - o[1]) * (from[1] - o[1]) > 0.0;
                    if ahead {
                        3
                    } else {
                        1
                    }
                }
            })
        };
        let mut best: Option<(u8, [f64; 2], Way)> = None;
        for w in ways {
            let x = self.uv(w.0)?;
            let t = turn(x)?;
            let first = match &best {
                None => true,
                Some((bt, bx, _)) => t < *bt || (t == *bt && orient(o, *bx, x)? == Ordering::Greater),
            };
            if first {
                best = Some((t, x, w));
            }
        }
        best.map(|b| b.2)
    }

    /// Walks round the cut face. Each step is a point, and how it was reached.
    fn walk(&self) -> Result<Vec<(At, Step)>, Fail> {
        let counts = |p: usize| self.node.get(p) != Some(&ASIDE);
        let steps =
            self.next.iter().enumerate().filter(|(p, n)| n.is_some() && counts(*p)).count() + 2 * self.cuts.len();
        // Start along a loop, or along the only cut between two poles.
        let first = (0..self.next.len()).find(|&p| counts(p) && self.next.get(p).is_some_and(|n| n.is_some()));
        let start = first.or(self.cuts.first().map(|c| c.a)).ok_or(Fail::Cut)?;
        let mut at = At { p: start, k: [0, 0] };
        let mut way = match first {
            Some(p) => (self.next.get(p).copied().flatten().ok_or(Fail::Cut)?, None),
            None => self.cuts.first().map(|c| (At { p: c.b, k: c.k }, Some(0))).ok_or(Fail::Cut)?,
        };
        let begin = (at, way);
        let mut out: Vec<(At, Step)> = Vec::with_capacity(steps + 4);
        for _ in 0..steps {
            let (to, cut) = way;
            let step = match cut {
                None => Step::Loop(self.kind.get(at.p).copied().unwrap_or(false)),
                Some(i) => Step::Cut(i),
            };
            let from = At { p: at.p, k: neg(to.k) };
            at = At { p: to.p, k: add(at.k, to.k) };
            out.push((at, step));
            if let Some(up) = self.pole.get(at.p).copied().flatten() {
                // Along the pole's line to the next cut that ends there, or this one again, one
                // period on: towards -u above the face, towards +u below it.
                let (p, k) = self.around(at, up)?;
                at = At { p, k };
                out.push((at, Step::Pole));
                let i = self.cuts.iter().position(|c| c.b == p || c.a == p).ok_or(Fail::Cut)?;
                let c = self.cuts.get(i).ok_or(Fail::Cut)?;
                way = if c.b == p {
                    (At { p: c.a, k: neg(c.k) }, Some(2 * i + 1))
                } else {
                    (At { p: c.b, k: c.k }, Some(2 * i))
                };
            } else {
                let from = self.uv(from).ok_or(Fail::Cut)?;
                way = self.onward(at.p, from).ok_or(Fail::Cut)?;
            }
        }
        let closed = at == begin.0 && way.0 == begin.1 .0 && way.1 == begin.1 .1;
        // Every way once: a way taken twice would leave another one out, and the walk would
        // have closed before.
        let mut seen: Vec<(usize, usize)> = Vec::with_capacity(steps);
        let mut prev = begin.0.p;
        for (q, s) in &out {
            match s {
                Step::Loop(_) => seen.push((0, prev)),
                Step::Cut(i) => seen.push((1, *i)),
                Step::Pole => {}
            }
            prev = q.p;
        }
        seen.sort_unstable();
        seen.dedup();
        if !closed || seen.len() != steps {
            return Err(Fail::Cut);
        }
        Ok(out)
    }

    /// The cut end that follows `at` on its pole's line, and its copy.
    fn around(&self, at: At, up: bool) -> Result<(usize, [i64; 2]), Fail> {
        let per = self.per[0].ok_or(Fail::Cut)?;
        let u = self.uv(at).ok_or(Fail::Cut)?[0];
        let node = self.node.get(at.p).ok_or(Fail::Cut)?;
        let mut best: Option<(f64, usize, [i64; 2])> = None;
        for (p, b) in self.pts.iter().enumerate() {
            let used = self.cuts.iter().any(|c| c.a == p || c.b == p);
            if self.node.get(p) != Some(node) || !used {
                continue;
            }
            // The copy of this end within one period of `u` on the way, not `at` itself.
            let mut k = ((u - b.uv[0]) / per + 0.5).floor() as i64;
            let gap = |k: i64| {
                let d = (b.uv[0] + k as f64 * per) - u;
                if up {
                    0.0 - d
                } else {
                    d
                }
            };
            let on = if up { -1 } else { 1 };
            if (p == at.p && k == at.k[0]) || gap(k) <= 0.0 {
                k += on;
            }
            let g = gap(k);
            if g > 0.0 && best.map_or(true, |x| g < x.0) {
                best = Some((g, p, [k, at.k[1]]));
            }
        }
        best.map(|b| (b.1, b.2)).ok_or(Fail::Cut)
    }
}

/// How a point of the walk was reached.
#[derive(Clone, Copy)]
enum Step {
    /// Along a loop; `true` for a TESS.EDGE segment.
    Loop(bool),
    /// Along cut `i / 2`, forwards when even.
    Cut(usize),
    /// Along the line of a pole.
    Pole,
}

/// A face cut open: its polygon with cut points numbered from `first_new`, and those points.
pub(super) struct Open {
    pub poly: Poly,
    /// The windows in it.
    pub holes: Vec<Poly>,
    pub new_points: Vec<[f64; 3]>,
    pub cuts: usize,
}

/// Whether a point lies on the line of a pole or apex.
pub(super) fn at_pole(poles: &[([f64; 2], [f64; 3])], uv: [f64; 2]) -> bool {
    poles.iter().any(|p| abs(p.0[1] - uv[1]) <= JOIN_REL * larger(1.0, abs(uv[1])))
}

/// Whether a boundary point is a pole or apex.
pub(super) fn meets_pole(s: Surf<'_>, polys: &[Poly]) -> bool {
    let poles = s.poles();
    polys.iter().any(|p| p.0.iter().any(|b| at_pole(&poles, b.uv)))
}

/// `-u` when the face lies below the pole: `d`, a step along its line known up to whole periods,
/// moved into `[-per, 0)`, or into `(0, per]` when it lies above. A step of no length is a whole
/// turn, because the face lies on one side of the loop there.
fn towards(d: f64, per: f64, below: bool) -> f64 {
    let x = if below { 0.0 - d } else { d };
    let r = x - per * (x / per).floor();
    let r = if r <= JOIN_REL * per { per } else { r };
    if below {
        0.0 - r
    } else {
        r
    }
}

/// Distance from `p` to the segment `a b`.
fn chord_distance(p: [f64; 3], a: [f64; 3], b: [f64; 3]) -> f64 {
    let (e, w) = (sub3(b, a), sub3(p, a));
    let ee = dot3(e, e);
    let t = if ee > 0.0 { dot3(w, e) / ee } else { 0.0 };
    let t = if t > 0.0 {
        if t < 1.0 {
            t
        } else {
            1.0
        }
    } else {
        0.0
    };
    norm3(core::array::from_fn(|i| w[i] - e[i] * t)).unwrap_or(f64::INFINITY)
}

/// Leads every loop that goes through a pole along the pole's line on the material side (rule 3a).
pub(super) fn turn_at_poles(s: Surf<'_>, loops: &mut [(Poly, [i64; 2])], reversed: bool) {
    let poles = s.poles();
    let Some(per) = s.periods()[0] else { return };
    for ((poly, kinds), wind) in loops.iter_mut() {
        let n = poly.len();
        let get = |m: usize| -> Option<BPt> {
            let mut b = *poly.get(m % n)?;
            b.uv[0] += ((m / n) as i64 * wind[0]) as f64 * per;
            Some(b)
        };
        // A point beside the poles, to start from.
        let Some(start) = poly.iter().position(|b| !at_pole(&poles, b.uv)) else { continue };
        let mut out: Poly = (Vec::with_capacity(n + 4), Vec::with_capacity(n + 4));
        let (mut turn, mut changed) = (0i64, false);
        let mut m = start;
        while m < start + n {
            let (Some(b), Some(kind)) = (get(m), kinds.get(m % n).copied()) else { break };
            let mut put = |mut b: BPt, kind: bool, turn: i64| {
                b.uv[0] += turn as f64 * per;
                out.0.push(b);
                out.1.push(kind);
            };
            if !at_pole(&poles, b.uv) {
                put(b, kind, turn);
                m += 1;
                continue;
            }
            let mut last = m;
            while last + 1 < start + n && get(last + 1).is_some_and(|c| c.ix == b.ix && at_pole(&poles, c.uv)) {
                last += 1;
            }
            let (Some(before), Some(z), Some(after)) = (m.checked_sub(1).and_then(get), get(last), get(last + 1))
            else {
                break;
            };
            let below = (before.uv[1] < b.uv[1]) != reversed;
            // The chart's own way along the pole stays; a single point gets one.
            let (from, to) = if last == m { (before.uv[0], after.uv[0]) } else { (b.uv[0], z.uv[0]) };
            let t = ((towards(to - from, per, below) - (to - from)) / per + 0.5).floor() as i64;
            changed |= t != 0 || last == m;
            put(BPt { uv: [from, b.uv[1]], ..b }, kind, turn);
            for q in m + 1..last {
                if let (Some(c), Some(&k)) = (get(q), kinds.get(q % n)) {
                    put(c, k, turn);
                }
            }
            turn += t;
            let kind = last > m && kinds.get(last % n).copied().unwrap_or(false);
            put(BPt { uv: [to, z.uv[1]], ..z }, kind, turn);
            m = last + 1;
        }
        if changed {
            wind[0] += turn;
            *poly = out.0;
            *kinds = out.1;
        }
    }
}

/// Gives a point that a polygon meets again the uv it had before, so that the two sides of a slit
/// coincide: in the same copy of the chart, or with `copies` in any.
pub(super) fn join_slits(s: Surf<'_>, poly: &mut Poly, copies: bool) {
    let (per, poles) = (s.periods(), s.poles());
    let mut seen: BTreeMap<u64, Vec<[f64; 2]>> = BTreeMap::new();
    for b in poly.0.iter_mut().filter(|b| !at_pole(&poles, b.uv)) {
        let old = seen.entry(b.ix).or_default();
        let place = |f: &[f64; 2]| -> [f64; 2] {
            core::array::from_fn(|i| match per[i] {
                Some(p) if copies => f[i] + ((b.uv[i] - f[i]) / p + 0.5).floor() * p,
                _ => f[i],
            })
        };
        let near = |uv: &[f64; 2]| (0..2).all(|i| abs(uv[i] - b.uv[i]) <= JOIN_REL * larger(1.0, abs(uv[i])));
        match old.iter().map(place).find(near) {
            Some(uv) => b.uv = uv,
            None => old.push(b.uv),
        }
    }
}

/// Whether a closed polygon runs round the material inside it. A slit, run out and back, holds
/// nothing: its steps are left out, because rounding would give it an area of either sign.
fn runs_round(poly: &[BPt], reversed: bool) -> bool {
    // Zero of either sign is one place.
    let bits = |p: [f64; 2]| p.map(|x| (x + 0.0).to_bits());
    let steps = || poly.iter().zip(poly.iter().skip(1).chain(poly.first())).map(|(a, b)| (a.uv, b.uv));
    let mut count: BTreeMap<_, i64> = BTreeMap::new();
    for (a, b) in steps() {
        *count.entry((bits(a), bits(b))).or_default() += 1;
    }
    let o = poly.first().map_or([0.0; 2], |p| p.uv);
    let mut sum = 0.0;
    for (a, b) in steps() {
        if count.get(&(bits(b), bits(a))) == count.get(&(bits(a), bits(b))) {
            continue;
        }
        let (a, b) = ([a[0] - o[0], a[1] - o[1]], [b[0] - o[0], b[1] - o[1]]);
        sum += a[0] * b[1] - a[1] * b[0];
    }
    if reversed {
        sum < 0.0
    } else {
        sum > 0.0
    }
}

/// Whether the loops bound a polygon that holds the face: none winds, and those that run round their
/// inside hold the others.
pub(super) fn is_polygon(loops: &[(Poly, [i64; 2])], reversed: bool) -> bool {
    if loops.iter().any(|l| l.1 != [0, 0]) {
        return false;
    }
    let all = |want: bool| {
        uv_box(loops.iter().filter(|l| runs_round(&l.0 .0, reversed) == want).flat_map(|l| l.0 .0.iter().map(|b| b.uv)))
    };
    let ((lo, hi), (l, h)) = (all(true), all(false));
    let holes = l[0] <= h[0];
    lo[0] <= hi[0] && (!holes || (0..2).all(|i| lo[i] <= l[i] && h[i] <= hi[i]))
}

/// Divides every step along the line of a pole at the columns `x0 + (w i) / nx` of the seed grid
/// (metric coordinates, `u = x / su`).
pub(super) fn divide_pole_lines(s: Surf<'_>, poly: &mut Poly, x0: f64, w: f64, nx: usize, su: f64) {
    let poles = s.poles();
    let (old, old_kinds) = (core::mem::take(&mut poly.0), core::mem::take(&mut poly.1));
    let Some(mut last) = old.last().copied() else {
        return;
    };
    for (b, kind) in old.iter().zip(old_kinds) {
        if last.ix == b.ix && at_pole(&poles, b.uv) && at_pole(&poles, last.uv) {
            let up = last.uv[0] < b.uv[0];
            for i in 1..nx {
                let i = if up { i } else { nx - i };
                let u = (x0 + (w * i as f64) / nx as f64) / su;
                if (last.uv[0] < u && u < b.uv[0]) || (b.uv[0] < u && u < last.uv[0]) {
                    poly.0.push(BPt { uv: [u, b.uv[1]], ..*b });
                    poly.1.push(false);
                }
            }
        }
        poly.0.push(*b);
        poly.1.push(kind);
        last = *b;
    }
}

/// How far the surface at the middle of a line of the chart is from the middle of its chord.
fn sagitta(s: Surf<'_>, a: [f64; 2], b: [f64; 2]) -> Option<f64> {
    let middle = s.point(core::array::from_fn(|i| 0.5 * (a[i] + b[i]))).ok()?;
    let (p, q) = (s.point(a).ok()?, s.point(b).ok()?);
    norm3(core::array::from_fn(|i| middle[i] - 0.5 * (p[i] + q[i])))
}

/// Whether `q` is inside the polygon `c`; `None` when it is on it.
fn holds(c: &[[f64; 2]], q: [f64; 2]) -> Option<bool> {
    let mut inside = false;
    for (a, b) in c.iter().zip(c.iter().skip(1).chain(c.first())) {
        if a == b {
            continue;
        }
        let side = orient(*a, *b, q)?;
        if side == Ordering::Equal && (0..2).all(|i| (a[i] <= q[i] && q[i] <= b[i]) || (b[i] <= q[i] && q[i] <= a[i])) {
            return None;
        }
        // Upwards with `q` on the left, or downwards with `q` on the right.
        if (a[1] <= q[1]) != (b[1] <= q[1]) && (side == Ordering::Greater) == (a[1] <= q[1]) {
            inside = !inside;
        }
    }
    Some(inside)
}

/// The middle of the widest range of `u` that no polygon of `loops` reaches.
fn free_meridian<'a>(loops: impl Iterator<Item = &'a Poly>, per: f64) -> Option<f64> {
    let mut spans: Vec<(f64, f64)> = Vec::new();
    for l in loops {
        let (lo, hi) = uv_box(l.0.iter().map(|b| b.uv));
        let from = lo[0] - (lo[0] / per).floor() * per;
        spans.push((from, from + (hi[0] - lo[0])));
    }
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let first = spans.first()?.0;
    // What the spans before reach round the end of the period.
    let mut to = spans.iter().fold(f64::NEG_INFINITY, |m, s| larger(m, s.1)) - per;
    let mut best: Option<(f64, f64)> = None;
    for (from, end) in spans.into_iter().chain([(first + per, 0.0)]) {
        if from > to && best.is_none_or(|(w, _)| w < from - to) && to.is_finite() {
            best = Some((from - to, to * 0.5 + from * 0.5));
        }
        to = larger(to, end);
    }
    best.map(|b| b.1)
}

/// Cuts the face open (module docs). `loops` are the boundary polygons, each with the periods it
/// winds. The points on a cut have the seed spacing of the opened polygon; a cut from the apex
/// of a cone is a straight line and has none.
pub(super) fn open(job: Job<'_>, loops: &[(Poly, [i64; 2])], work: &mut u64) -> Result<Open, Fail> {
    let window: Vec<bool> = loops.iter().map(|l| l.1 == [0, 0] && runs_round(&l.0 .0, !job.reversed)).collect();
    let per = job.chart.s.periods();
    let mut tries: Vec<Vec<bool>> = Vec::new();
    if per[1].is_some() && window.iter().all(|&w| w) {
        for base in 0..loops.len().min(BASES) {
            tries.push((0..loops.len()).map(|j| j != base).collect());
        }
    } else {
        tries.push(window);
    }
    tries.retain(|t| t.iter().any(|&w| w));
    for aside in tries {
        match open_with(job, loops, &aside, work) {
            Err(Fail::Cut) => {}
            x => return x,
        }
    }
    open_with(job, loops, &vec![false; loops.len()], work)
}

/// [`open`], with the loops of `aside` left without a cut.
fn open_with(job: Job<'_>, loops: &[(Poly, [i64; 2])], aside: &[bool], work: &mut u64) -> Result<Open, Fail> {
    let per = job.chart.s.periods();
    let (s, first_new, params) = (job.chart.s, job.first_new, job.params);
    let mut net = Net {
        per,
        metric: [1.0; 2],
        pts: Vec::new(),
        node: Vec::new(),
        next: Vec::new(),
        prev: Vec::new(),
        kind: Vec::new(),
        pole: Vec::new(),
        cuts: Vec::new(),
        job,
    };
    let mut new_points: Vec<[f64; 3]> = Vec::new();
    let mut nodes = 0;
    for (((poly, kinds), wind), &aside) in loops.iter().zip(aside) {
        let (base, n) = (net.pts.len(), poly.len());
        if n < 2 {
            return Err(Fail::Cut);
        }
        // The polygon as given: `m -> m + 1`, the last one back to the first, a winding on.
        let w = *wind;
        for (m, p) in poly.iter().enumerate() {
            let on = At { p: base + (m + 1) % n, k: if m + 1 == n { w } else { [0, 0] } };
            let back = At { p: base + (m + n - 1) % n, k: if m == 0 { neg(w) } else { [0, 0] } };
            // `kinds[m]` is that of the segment that ends at `m`.
            let (k_on, k_back) = (kinds.get((m + 1) % n), kinds.get(m));
            net.pts.push(*p);
            net.node.push(if aside { ASIDE } else { nodes });
            net.pole.push(None);
            let (next, prev, kind) = if net.job.reversed { (back, on, k_back) } else { (on, back, k_on) };
            net.next.push(Some(next));
            net.prev.push(Some(prev));
            net.kind.push(kind.copied().unwrap_or(false));
        }
        nodes += usize::from(!aside);
    }
    // The poles inside the face; the one of the greater v lies above it.
    let mut poles = Vec::new();
    for (uv, at) in s.poles() {
        if net.pts.iter().any(|p| at_pole(&[(uv, at)], p.uv)) {
            continue;
        }
        let inside = match net.job.classify(uv)? {
            TrimClass::Inside => true,
            TrimClass::Outside => false,
            TrimClass::OnBoundary => return Err(Fail::Cut),
        };
        if inside {
            poles.push((uv, at));
        }
    }
    if let (Some(per), true) = (per[0], nodes == 0 && !aside.is_empty()) {
        let u = free_meridian(loops.iter().map(|l| &l.0), per).ok_or(Fail::Cut)?;
        for p in poles.iter_mut() {
            p.0[0] = u;
        }
    }
    for (i, (uv, at)) in poles.iter().enumerate() {
        // Whether the rest of the face lies below it.
        let other = net.pts.first().map(|p| p.uv[1]).or(poles.get(1 - i.min(1)).map(|p| p.0[1]));
        let up = other.is_some_and(|v| v < uv[1]);
        let ix = first_new + new_points.len() as u64;
        new_points.push(*at);
        net.pts.push(BPt { ix, uv: *uv, tag: (0, 0) });
        net.node.push(nodes);
        net.next.push(None);
        net.prev.push(None);
        net.kind.push(false);
        net.pole.push(Some(up));
        nodes += 1;
    }
    // The face is a whole torus less its loops, not a patch with holes.
    let around = |p: &Poly| !runs_round(&p.0, net.job.reversed);
    let handles = per[0].is_some() && per[1].is_some() && loops.iter().all(|l| l.1 == [0, 0] && around(&l.0));
    if nodes == 0 {
        return Err(Fail::Cut);
    }
    let (lo, hi) = uv_box(net.pts.iter().map(|p| p.uv));
    net.metric = metric_at(s, lo, hi)?;
    // From some of the points first, which is enough unless the ways between the loops are narrow.
    let stride = (net.pts.len() / CUT_STARTS).max(1);
    let (points, before) = (net.pts.len(), stride > 1);
    match net.choose(nodes, handles, stride, work) {
        Err(Fail::Cut) if before => {
            net.cuts.clear();
            net.truncate(points);
            net.choose(nodes, handles, 1, work)?;
        }
        x => x?,
    }
    let walk = net.walk()?;

    // The spacing for the opened box, then the polygon with the cuts divided.
    let mut corners = Vec::with_capacity(walk.len());
    for (at, step) in &walk {
        let uv = net.uv(*at).ok_or(Fail::Cut)?;
        corners.push((*at, uv, *step));
    }
    let (lo, hi) = uv_box(corners.iter().map(|c| c.1));
    // The windows, in the copy inside.
    let outline: Vec<[f64; 2]> = corners.iter().map(|c| c.1).collect();
    let mut holes = Vec::new();
    for ((poly, kinds), _) in loops.iter().zip(aside).filter(|(_, &aside)| aside).map(|x| x.0) {
        let q = poly.first().ok_or(Fail::Cut)?.uv;
        let copies = |i: usize| match per[i] {
            Some(p) => ((lo[i] - q[i]) / p).floor() as i64..=((hi[i] - q[i]) / p).ceil() as i64,
            None => 0..=0,
        };
        let to = |uv: [f64; 2], k: [i64; 2]| -> [f64; 2] {
            core::array::from_fn(|i| per[i].map_or(uv[i], |p| uv[i] + k[i] as f64 * p))
        };
        let mut at = Vec::new();
        for ku in copies(0) {
            for kv in copies(1) {
                spend(work, outline.len() as u64, params.max_work)?;
                if holds(&outline, to(q, [ku, kv])).ok_or(Fail::Cut)? {
                    at.push([ku, kv]);
                }
            }
        }
        let &[k] = at.as_slice() else { return Err(Fail::Cut) };
        holes.push((poly.iter().map(|b| BPt { uv: to(b.uv, k), ..*b }).collect(), kinds.clone()));
    }
    let metric = metric_at(s, lo, hi)?;
    let h = seed_grid(s, lo, hi, metric, params, None)?.spacing.map(|x| x.0);
    let apex = matches!(s, Surf::A(AnalyticSurface::Cone(_)));
    let along = |a: [f64; 2], b: [f64; 2], x: f64| -> [f64; 2] { core::array::from_fn(|c| a[c] + (b[c] - a[c]) * x) };
    let between = |a: [f64; 2], b: [f64; 2], i: usize, n: usize| along(a, b, i as f64 / n as f64);
    // The largest angle between the normals at the ends of a part.
    let bend = |a: [f64; 2], b: [f64; 2], n: usize| -> f64 {
        let normal = |i: usize| unit_normal(s, between(a, b, i, n), metric);
        let normals: Vec<_> = (0..=n).map(normal).collect();
        normals.windows(2).fold(0.0, |most, w| match w {
            [Some(p), Some(q)] => larger(most, angle(*p, *q)),
            _ => most,
        })
    };
    let parts = |a: [f64; 2], b: [f64; 2]| -> usize {
        let Some(h) = h else { return 1 };
        let long = hypot((b[0] - a[0]) * metric[0], (b[1] - a[1]) * metric[1]).unwrap_or(0.0) / h;
        // A half more points halve the sagitta of a part, and more.
        let n = (if params.refined_to_rad.is_some() { 1.5 * long } else { long }).ceil();
        let mut n = if n >= 1.0 && n <= MAX_CUT_POINTS as f64 {
            n as usize
        } else if n > 1.0 {
            MAX_CUT_POINTS
        } else {
            1
        };
        if let Some(most) = params.refined_to_rad {
            while n < MAX_CUT_POINTS && bend(a, b, n) > most {
                n = (2 * n).min(MAX_CUT_POINTS);
            }
        }
        n
    };
    // First new point of each cut, its number of parts, and how much of it the last one is.
    let mut lines: Vec<(u64, usize, f64)> = Vec::with_capacity(net.cuts.len());
    let to = |i: usize, n: usize, last: f64| i as f64 / (n - 1).max(1) as f64 * (1.0 - last);
    for c in &net.cuts {
        let ends = (net.uv(At { p: c.a, k: [0, 0] }), net.uv(At { p: c.b, k: c.k }));
        let (Some(a), Some(b)) = ends else {
            return Err(Fail::Cut);
        };
        let at_pole = net.pole.get(c.b).copied().flatten().is_some();
        let long = hypot((b[0] - a[0]) * metric[0], (b[1] - a[1]) * metric[1]).unwrap_or(0.0);
        let (n, last) = match h {
            _ if apex && at_pole => (1, 1.0),
            // Nearer to a pole than the seeds, a point would stand between the cut and the pole's line:
            // triangles would join the pole with the point before it.
            Some(h) if at_pole && long > h => {
                // The chart's lengths are rounded, so the arc itself is measured.
                let mut last = h / long;
                for _ in 0..4 {
                    let off = sagitta(s, along(a, b, 1.0 - last), b).ok_or(Fail::SurfaceEval)?;
                    if off <= 0.9 * params.chordal_m {
                        break;
                    }
                    last *= 0.8;
                }
                (1 + parts(a, along(a, b, 1.0 - last)), last)
            }
            _ if at_pole => (1, 1.0),
            _ => {
                let n = parts(a, b);
                (n, 1.0 / n as f64)
            }
        };
        lines.push((first_new + new_points.len() as u64, n, last));
        for i in 1..n {
            new_points.push(s.point(along(a, b, to(i, n, last))).map_err(|_| Fail::SurfaceEval)?);
        }
    }
    let mut poly: Vec<BPt> = Vec::new();
    let mut kinds: Vec<bool> = Vec::new();
    let mut last = corners.last().ok_or(Fail::Cut)?.1;
    for (at, uv, step) in corners {
        let here = *net.pts.get(at.p).ok_or(Fail::Cut)?;
        let mut kind = false;
        match step {
            Step::Loop(k) => kind = k,
            Step::Cut(i) => {
                let &(first, n, tail) = lines.get(i / 2).ok_or(Fail::Cut)?;
                // Both sides divide the cut from its own first end.
                for m in 1..n {
                    let q = if i % 2 == 0 { m } else { n - m };
                    let (a, b) = if i % 2 == 0 { (last, uv) } else { (uv, last) };
                    let p = along(a, b, to(q, n, tail));
                    poly.push(BPt { ix: first + q as u64 - 1, uv: p, tag: (0, 0) });
                    kinds.push(false);
                }
            }
            // Divided with the seed columns afterwards.
            Step::Pole => {}
        }
        poly.push(BPt { uv, ..here });
        kinds.push(kind);
        last = uv;
    }
    Ok(Open { poly: (poly, kinds), holes, new_points, cuts: net.cuts.len() })
}
