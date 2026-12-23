//! Joins loose faces: ends of edges that lie together become one vertex, edges with the same
//! course one edge, and faces that share edges are turned alike.

use std::collections::{BTreeMap, BTreeSet};

use super::face::{Edge, Face, Faces, Use};
use super::geom::{axpy, dist, dot, scale, sub, Piece, Shape, P3};
use super::EntError;

/// Points of a cell that others are compared with; more of them are joined through the finer
/// cells.
const CELL_POINTS: usize = 64;
/// Tracked memory of an edge while faces are joined.
const EDGE_BYTES: u64 = 512;

/// Faces that hang together.
#[derive(Debug, Clone, Default)]
pub(super) struct Part {
    /// Places in the list of faces, ascending.
    pub faces: Vec<usize>,
    /// Every edge has two uses in opposite directions.
    pub closed: bool,
    pub open_edges: usize,
}

/// What came of joining.
#[derive(Debug, Default)]
pub(super) struct Joined {
    pub all: Faces,
    /// The loops of each face over the edges of `all`.
    pub loops: Vec<Vec<Vec<Use>>>,
    pub turned: Vec<bool>,
    pub parts: Vec<Part>,
    /// The largest distance that was closed.
    pub gap: f64,
    /// Edges that more than two faces meet in; they stay open.
    pub shared_by_many: usize,
}

/// A piece of an edge of one loop.
struct Sub {
    piece: Piece,
    ends: [usize; 2],
    /// Points along it, and how far it may bulge between two of them.
    line: Vec<P3>,
    sag: f64,
}

impl Sub {
    fn new(piece: Piece, ends: [usize; 2]) -> Sub {
        // Each span of a B-spline is looked at more than once: a wave may be at its middle
        // wherever sixteen steps meet it.
        let spans = match &piece.shape {
            Shape::Nurbs(n) => n.ctrl().len().saturating_sub(n.degree()),
            _ => 1,
        };
        let n = (4 * spans).clamp(16, 512) as u32;
        let at = |i: u32| piece.part(f64::from(i) / f64::from(2 * n));
        let straight = matches!(piece.shape, Shape::Line(..));
        let line: Vec<P3> = if straight { vec![at(0), at(2 * n)] } else { (0..=n).map(|i| at(2 * i)).collect() };
        let bulge = |i: u32| match (line.get(i as usize), line.get(i as usize + 1)) {
            (Some(&a), Some(&b)) => apart(at(2 * i + 1), a, b),
            _ => 0.0,
        };
        let mut sag = if straight { 0.0 } else { (0..n).map(bulge).fold(0.0, f64::max) };
        if let (true, Shape::Nurbs(c)) = (4 * spans > n as usize, &piece.shape) {
            // Too many spans for that: the points that it is made of say how far it goes.
            // Each is compared with the steps about its place in the row.
            let all = c.ctrl().len();
            let off = |(i, p): (usize, &P3)| {
                let near = line.windows(2).skip((i * n as usize / all).saturating_sub(8)).take(16);
                near.map(|w| apart(*p, w[0], w[1])).fold(f64::INFINITY, f64::min)
            };
            sag = c.ctrl().iter().enumerate().map(off).fold(sag, f64::max);
        }
        Sub { piece, ends, line, sag }
    }

    /// What it takes, for the budget.
    fn bytes(piece: &Piece) -> u64 {
        let own = match &piece.shape {
            Shape::Nurbs(n) => 128 * n.ctrl().len() as u64,
            _ => 0,
        };
        EDGE_BYTES + own
    }

    fn copy(&self) -> Sub {
        Sub { piece: self.piece.clone(), ends: self.ends, line: self.line.clone(), sag: self.sag }
    }

    /// Whether `p` may lie on it: a cheap look before the exact one.
    fn near(&self, p: P3, tol: f64) -> bool {
        let far = tol + 3.0 * self.sag;
        self.line.windows(2).any(|w| matches!(w, [a, b] if apart(p, *a, *b) <= far))
    }
}

/// The distance of `p` from the straight line between two points.
fn apart(p: P3, a: P3, b: P3) -> f64 {
    let d = sub(b, a);
    let l = dot(d, d);
    let t = if l > 0.0 { (dot(sub(p, a), d) / l).clamp(0.0, 1.0) } else { 0.0 };
    dist(p, axpy(a, t, d))
}

struct Grid {
    size: f64,
    cells: BTreeMap<[i64; 3], Vec<usize>>,
}

impl Grid {
    fn cell(&self, p: P3) -> [i64; 3] {
        // A cast of a float to an integer saturates.
        p.map(|x| (x / self.size).floor() as i64)
    }

    fn near(&self, p: P3) -> impl Iterator<Item = usize> + '_ {
        let c = self.cell(p);
        (0..27)
            .filter_map(move |i: i64| {
                let d = [i % 3 - 1, i / 3 % 3 - 1, i / 9 - 1];
                self.cells.get(&[0, 1, 2].map(|k| c[k].saturating_add(d[k])))
            })
            .flatten()
            .copied()
    }
}

fn root(up: &mut [usize], mut i: usize) -> usize {
    while let Some(&p) = up.get(i) {
        if p == i {
            break;
        }
        let over = up.get(p).copied().unwrap_or(p);
        if let Some(u) = up.get_mut(i) {
            *u = over;
        }
        i = over;
    }
    i
}

/// Vertices within `tol` of each other become one, at the middle of its members.
fn cluster(points: &[P3], tol: f64) -> (Vec<usize>, Vec<P3>, f64) {
    let mut up: Vec<usize> = (0..points.len()).collect();
    let mut grid = Grid { size: tol, cells: BTreeMap::new() };
    // Points of one cell of this size are all within `tol`, so that many points in a small place
    // are looked at once each.
    let mut fine: BTreeMap<[i64; 3], usize> = BTreeMap::new();
    let small = Grid { size: 0.5 * tol, cells: BTreeMap::new() };
    for (i, &p) in points.iter().enumerate() {
        let same = *fine.entry(small.cell(p)).or_insert(i);
        if same != i {
            let (a, b) = (root(&mut up, i), root(&mut up, same));
            if let Some(u) = up.get_mut(a.max(b)) {
                *u = a.min(b);
            }
        }
        let close: Vec<usize> = grid.near(p).filter(|&j| points.get(j).is_some_and(|&q| dist(p, q) <= tol)).collect();
        for j in close {
            let (a, b) = (root(&mut up, i), root(&mut up, j));
            if let Some(u) = up.get_mut(a.max(b)) {
                *u = a.min(b);
            }
        }
        let c = grid.cell(p);
        // Equal points need to stand in the grid only once.
        let here = grid.cells.entry(c).or_default();
        let known =
            |&j: &usize| points.get(j).is_some_and(|&q| small.cell(q) == small.cell(p) && dist(p, q) <= 1e-3 * tol);
        if here.len() < CELL_POINTS && !here.iter().any(known) {
            here.push(i);
        }
    }
    let mut number: BTreeMap<usize, usize> = BTreeMap::new();
    let mut of = Vec::with_capacity(points.len());
    let mut sums: Vec<(P3, f64)> = Vec::new();
    let mut first: Vec<P3> = Vec::new();
    for (i, &p) in points.iter().enumerate() {
        let r = root(&mut up, i);
        let n = *number.entry(r).or_insert_with(|| {
            sums.push(([0.0; 3], 0.0));
            first.push(p);
            sums.len() - 1
        });
        of.push(n);
        if let (Some(s), Some(&f)) = (sums.get_mut(n), first.get(n)) {
            // Summed from the first point on, so that equal points stay exact.
            s.0 = axpy(s.0, 1.0, [p[0] - f[0], p[1] - f[1], p[2] - f[2]]);
            s.1 += 1.0;
        }
    }
    let middle: Vec<P3> = sums.iter().zip(&first).map(|((s, n), &f)| axpy(f, 1.0, scale(1.0 / n, *s))).collect();
    let mut gap = 0.0f64;
    let mut far: Vec<f64> = vec![0.0; middle.len()];
    for (&n, &p) in of.iter().zip(points) {
        if let (Some(&m), Some(f)) = (middle.get(n), far.get_mut(n)) {
            *f = f.max(dist(m, p));
            gap = gap.max(2.0 * *f);
        }
    }
    (of, middle, gap)
}

/// Whether `a` runs where `b` does: the largest distance, and whether in the same direction.
fn alike(a: &Sub, b: &Sub, tol: f64) -> Option<(f64, bool)> {
    let [lo, hi] = b.piece.bounds();
    let mut worst = 0.0f64;
    let mut at = [0.0; 3];
    for (s, t) in [0.25, 0.5, 0.75].into_iter().zip(&mut at) {
        let p = a.piece.part(s);
        if (0..3).any(|k| !(p[k] >= lo[k] - tol && p[k] <= hi[k] + tol)) {
            return None;
        }
        let (x, d) = b.piece.project(p)?;
        if d > tol {
            return None;
        }
        worst = worst.max(d);
        *t = (x - b.piece.range[0]) / (b.piece.range[1] - b.piece.range[0]);
    }
    let same = if a.ends[0] == a.ends[1] {
        let step = at[1] - at[0];
        step - step.floor() < 0.5
    } else {
        a.ends == b.ends
    };
    Some((worst, same))
}

/// Pairs edges with the same ends and course: the place of the group of each, and its direction
/// in it.
#[allow(clippy::type_complexity)]
fn pair(
    subs: &[Sub],
    tol: f64,
    gap: &mut f64,
    step: &mut dyn FnMut(u64) -> Result<(), EntError>,
) -> Result<(Vec<(usize, bool)>, Vec<Vec<usize>>), EntError> {
    let mut by_ends: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();
    let mut of = Vec::with_capacity(subs.len());
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut looked = 0u64;
    for (i, s) in subs.iter().enumerate() {
        let key = (s.ends[0].min(s.ends[1]), s.ends[0].max(s.ends[1]));
        let list = by_ends.entry(key).or_default();
        let mut found = None;
        for &g in list.iter() {
            looked += 1;
            if looked % 256 == 0 {
                step(0)?;
            }
            let first = groups.get(g).and_then(|m| m.first()).and_then(|&f| subs.get(f));
            if !first.is_some_and(|f| s.line.get(s.line.len() / 2).is_none_or(|&p| f.near(p, tol))) {
                continue;
            }
            if let Some((d, same)) = first.and_then(|f| alike(s, f, tol)) {
                *gap = gap.max(d);
                found = Some((g, same));
                break;
            }
        }
        let (g, same) = found.unwrap_or_else(|| {
            groups.push(Vec::new());
            list.push(groups.len() - 1);
            (groups.len() - 1, true)
        });
        if let Some(m) = groups.get_mut(g) {
            m.push(i);
        }
        of.push((g, same));
    }
    Ok((of, groups))
}

/// Joins `faces`, whose edges are those of `all`. `step` charges memory and says whether to
/// stop.
pub(super) fn join(
    all: &Faces,
    faces: &[&Face],
    tol: f64,
    step: &mut dyn FnMut(u64) -> Result<(), EntError>,
) -> Result<Joined, EntError> {
    // The edges of the loops, each with ends of its own.
    let mut subs: Vec<Sub> = Vec::new();
    let mut points: Vec<P3> = Vec::new();
    let mut names: BTreeMap<usize, usize> = BTreeMap::new();
    let mut loops: Vec<Vec<Vec<(usize, bool)>>> = Vec::with_capacity(faces.len());
    for f in faces {
        let mut own = Vec::with_capacity(f.loops.len());
        for l in &f.loops {
            let of = |u: &Use| all.edges.get(u.edge).map_or(0, |e| Sub::bytes(&e.piece));
            step(l.iter().map(of).sum())?;
            let mut uses = Vec::with_capacity(l.len());
            for u in l {
                let Some(e) = all.edges.get(u.edge) else { continue };
                let ends = e.ends.map(|v| {
                    *names.entry(v).or_insert_with(|| {
                        points.push(all.vertices.get(v).copied().unwrap_or([f64::NAN; 3]));
                        points.len() - 1
                    })
                });
                subs.push(Sub::new(e.piece.clone(), ends));
                uses.push((subs.len() - 1, u.forward));
            }
            own.push(uses);
        }
        loops.push(own);
    }
    let (of, middle, mut gap) = cluster(&points, tol);
    for s in &mut subs {
        s.ends = s.ends.map(|v| of.get(v).copied().unwrap_or(v));
    }
    let point = |s: &Sub| s.ends[0] == s.ends[1] && s.piece.is_point(2.0 * tol);
    for l in loops.iter_mut().flatten() {
        l.retain(|(i, _)| subs.get(*i).is_some_and(|s| !point(s)));
    }
    // Edges that find no partner are cut where an end of another such edge lies on them.
    let used: Vec<usize> = loops.iter().flatten().flatten().map(|u| u.0).collect();
    let (_, groups) = {
        let kept: Vec<Sub> = used.iter().filter_map(|&i| subs.get(i)).map(Sub::copy).collect();
        pair(&kept, tol, &mut 0.0, step)?
    };
    let lonely: BTreeSet<usize> =
        groups.iter().filter(|g| g.len() == 1).flatten().filter_map(|&i| used.get(i).copied()).collect();
    let mut ends: Vec<(P3, usize)> = lonely
        .iter()
        .filter_map(|&i| subs.get(i))
        .flat_map(|s| s.ends)
        .collect::<BTreeSet<usize>>()
        .into_iter()
        .filter_map(|v| Some((*middle.get(v)?, v)))
        .collect();
    ends.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]).then(a.1.cmp(&b.1)));
    let mut parts_of: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for &i in &lonely {
        step(0)?;
        let Some(s) = subs.get(i) else { continue };
        let [lo, hi] = s.piece.bounds();
        let from = ends.partition_point(|e| e.0[0] < lo[0] - tol);
        let mut cuts: Vec<(f64, usize)> = Vec::new();
        for (p, v) in ends.iter().skip(from).take_while(|e| e.0[0] <= hi[0] + tol) {
            if s.ends.contains(v) || (1..3).any(|k| p[k] < lo[k] - tol || p[k] > hi[k] + tol) {
                continue;
            }
            step(0)?;
            if let Some((t, d)) = s.piece.project(*p) {
                if d <= tol && t > s.piece.range[0] && t < s.piece.range[1] {
                    gap = gap.max(d);
                    cuts.push((t, *v));
                }
            }
        }
        if cuts.is_empty() {
            continue;
        }
        step(Sub::bytes(&s.piece).saturating_mul(cuts.len() as u64 + 1))?;
        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
        cuts.push((s.piece.range[1], s.ends[1]));
        let mut at = (s.piece.range[0], s.ends[0]);
        let made: Option<Vec<Sub>> = cuts
            .iter()
            .map(|&next| {
                let piece = s.piece.cut(at.0, next.0)?;
                let sub = Sub::new(piece, [at.1, next.1]);
                at = next;
                Some(sub)
            })
            .collect();
        if let Some(made) = made {
            let first = subs.len();
            let n = made.len();
            subs.extend(made);
            parts_of.insert(i, (first..first + n).collect());
        }
    }
    for l in loops.iter_mut().flatten() {
        let old = std::mem::take(l);
        for (i, forward) in old {
            match parts_of.get(&i) {
                None => l.push((i, forward)),
                Some(p) if forward => l.extend(p.iter().map(|&k| (k, true))),
                Some(p) => l.extend(p.iter().rev().map(|&k| (k, false))),
            }
        }
        l.retain(|(i, _)| subs.get(*i).is_some_and(|s| !point(s)));
    }
    // The edges of the result, each with its uses: face, and whether along it.
    let used: Vec<usize> = loops.iter().flatten().flatten().map(|u| u.0).collect();
    let mut slot: BTreeMap<usize, usize> = BTreeMap::new();
    let mut kept: Vec<Sub> = Vec::with_capacity(used.len());
    for i in used {
        if let (Some(s), false) = (subs.get(i), slot.contains_key(&i)) {
            slot.insert(i, kept.len());
            kept.push(s.copy());
        }
    }
    step(0)?;
    let (of, groups) = pair(&kept, tol, &mut gap, step)?;
    let mut out = Joined { gap, turned: vec![false; faces.len()], ..Joined::default() };
    out.all.vertices = middle;
    let mut edge_of: Vec<Option<usize>> = Vec::with_capacity(groups.len());
    for g in &groups {
        let first = g.first().and_then(|&i| kept.get(i));
        if let (Some(s), true) = (first, g.len() <= 2) {
            out.all.edges.push(Edge { piece: s.piece.clone(), ends: s.ends });
            edge_of.push(Some(out.all.edges.len() - 1));
        } else {
            out.shared_by_many += 1;
            edge_of.push(None);
        }
    }
    let mut uses: BTreeMap<usize, Vec<(usize, bool)>> = BTreeMap::new();
    for (f, own) in loops.iter().enumerate() {
        let mut made = Vec::with_capacity(own.len());
        for l in own {
            let mut line = Vec::with_capacity(l.len());
            for &(i, forward) in l {
                let Some(&(g, same)) = slot.get(&i).and_then(|&k| of.get(k)) else { continue };
                let (edge, along) = match edge_of.get(g).copied().flatten() {
                    Some(e) => (e, forward == same),
                    None => {
                        let Some(s) = slot.get(&i).and_then(|&k| kept.get(k)) else { continue };
                        out.all.edges.push(Edge { piece: s.piece.clone(), ends: s.ends });
                        (out.all.edges.len() - 1, forward)
                    }
                };
                uses.entry(edge).or_default().push((f, along));
                line.push(Use { edge, forward: along });
            }
            if !line.is_empty() {
                made.push(line);
            }
        }
        out.loops.push(made);
    }
    turn_alike(&mut out, &uses);
    Ok(out)
}

/// Turns the faces of each part so that a shared edge is run both ways, and counts what is
/// open.
fn turn_alike(out: &mut Joined, uses: &BTreeMap<usize, Vec<(usize, bool)>>) {
    let n = out.loops.len();
    let mut next: Vec<Vec<(usize, bool)>> = vec![Vec::new(); n];
    let mut open: Vec<usize> = vec![0; n];
    let mut twisted: BTreeSet<usize> = BTreeSet::new();
    for u in uses.values() {
        match u.as_slice() {
            &[(f, a), (g, b)] if f != g => {
                // Two faces that run an edge the same way lie against each other.
                if let Some(l) = next.get_mut(f) {
                    l.push((g, a == b));
                }
                if let Some(l) = next.get_mut(g) {
                    l.push((f, a == b));
                }
            }
            &[(f, a), (_, b)] => {
                if a == b {
                    twisted.insert(f);
                }
            }
            all => {
                for (f, _) in all {
                    if let Some(o) = open.get_mut(*f) {
                        *o += 1;
                    }
                }
            }
        }
    }
    let mut seen = vec![false; n];
    for start in 0..n {
        if seen.get(start) != Some(&false) {
            continue;
        }
        let mut part = Part { closed: true, ..Part::default() };
        let mut stack = vec![(start, false)];
        if let Some(s) = seen.get_mut(start) {
            *s = true;
        }
        while let Some((f, turn)) = stack.pop() {
            part.faces.push(f);
            part.open_edges += open.get(f).copied().unwrap_or(0);
            part.closed &= !twisted.contains(&f);
            if let Some(t) = out.turned.get_mut(f) {
                *t = turn;
            }
            for &(g, against) in next.get(f).into_iter().flatten() {
                let want = turn != against;
                match seen.get_mut(g) {
                    Some(s) if !*s => {
                        *s = true;
                        if let Some(t) = out.turned.get_mut(g) {
                            *t = want;
                        }
                        stack.push((g, want));
                    }
                    _ => part.closed &= out.turned.get(g) == Some(&want),
                }
            }
        }
        part.closed &= part.open_edges == 0;
        part.faces.sort_unstable();
        out.parts.push(part);
    }
}
