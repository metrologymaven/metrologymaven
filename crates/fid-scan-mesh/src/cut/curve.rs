//! Cut along a closed curve and cut-out of a selection (spec node `SCAN.MESHOP.CUT.CURVE`).
//!
//! # The curve cut
//!
//! Everything is decided in a plane across the direction, in which every point of the mesh and of the
//! curve has one pair of rounded coordinates; signs of turns between those are exact. For a direction
//! along an axis the coordinates are the point's own.
//!
//! 1. Every corner of the curve becomes a vertex of each triangle and edge it falls on.
//! 2. For one curve segment after the other, every edge that crosses it gets a vertex there. A triangle
//!    between two such edges is cut in three, one between an edge and a corner on the segment in two.
//!    An edge is split for all its triangles alike, so that no gaps arise.
//!
//! After this no triangle reaches across the curve. A triangle is inside when the curve passes an odd
//! number of times on one side of its centroid. The curve cuts everything along the direction; the
//! number of layers is the largest number of places where the line through a corner of the curve meets
//! the mesh.
//!
//! New vertices take the channels of the nearest corner of what they lie on.
use super::plane::{compact, write, Work, EMPTY};
use crate::edit::{cross, dot, edge, norm, point, scale, sides, sub, vertices, Result, Tri, BAD, V};
use crate::exact::turn;
use crate::{MeshOp, MeshOpBuilder, MeshOpError, MeshOpOutput, OpParams, ParamsWriter, Registered, VerifiedMeshView};
use fid_geo_types::Mesh;
use fid_types::Determinism;
use std::cmp::Ordering::{self, Equal, Greater, Less};
use std::collections::{BTreeMap, BTreeSet};

/// How far apart the ends of a closed curve may be, metres.
pub const CLOSURE_M: f64 = 1e-12;
const STRIPS: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Inside,
    Outside,
    /// The inside, then the outside.
    Both,
}

/// A closed curve and the direction it is projected along.
#[derive(Debug, Clone, PartialEq)]
pub struct Curve {
    /// The corners, the first not repeated.
    corners: Vec<V>,
    direction: V,
}
impl Curve {
    /// `points` ends where it starts, else `scan.mesh.curve_not_closed`. Repeated points count once.
    pub fn new(points: &[V], direction: V) -> Result<Curve> {
        let finite = points.iter().flatten().chain(&direction).all(|v| v.is_finite());
        if !finite || norm(direction).map_err(|_| BAD)? <= 0. {
            return Err(BAD);
        }
        let (Some(first), Some(last)) = (points.first(), points.last()) else { return Err(BAD) };
        if points.len() < 3 || norm(sub(*first, *last))? > CLOSURE_M {
            return Err(MeshOpError::Op { code: "scan.mesh.curve_not_closed" });
        }
        let mut corners = points.to_vec();
        corners.pop();
        corners.dedup();
        if corners.len() < 3 {
            return Err(BAD);
        }
        Ok(Curve { corners, direction })
    }
}

/// The mesh while it is cut.
struct Cutter {
    /// Unit axes across the direction.
    axes: [V; 2],
    points: Vec<V>,
    /// The coordinates across the direction, with a zero.
    flat: Vec<V>,
    rows: Vec<usize>,
    /// What each input triangle has become.
    pieces: Vec<Vec<Tri>>,
    /// Limits of each input triangle in `flat`, a little wider than it.
    limits: Vec<[f64; 4]>,
    /// The input triangles by their first coordinate, in strips of this width from this start.
    strips: Vec<Vec<usize>>,
    start: f64,
    width: f64,
}

fn flatten(axes: &[V; 2], p: V) -> V {
    [dot(p, axes[0]), dot(p, axes[1]), 0.]
}

impl Cutter {
    fn new(mesh: &Mesh, direction: V) -> Result<Cutter> {
        // Scaled first, so that a tiny direction keeps its digits.
        let size = direction.iter().fold(0., |m: f64, v| if v.abs() > m { v.abs() } else { m });
        let d = direction.map(|v| v / size);
        let least = (0..3).fold(0, |k, i| if d[i].abs() < d[k].abs() { i } else { k });
        let mut e = [0.; 3];
        e[least] = 1.;
        let unit = |v: V| -> Result<V> { Ok(scale(v, 1. / norm(v)?)) };
        let u = unit(cross(d, e))?;
        let axes = [u, unit(cross(d, u))?];
        let points = vertices(mesh)?;
        let flat: Vec<V> = points.iter().map(|&p| flatten(&axes, p)).collect();
        let largest = flat.iter().flatten().fold(0., |m: f64, v| if v.abs() > m { v.abs() } else { m });
        let pad = 1e-12 * largest;
        let mut limits = Vec::new();
        let mut range: Option<[f64; 2]> = None;
        for t in mesh.triangles() {
            let mut b = [f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY];
            for v in t {
                let q = point(&flat, v)?;
                for k in 0..2 {
                    if q[k] - pad < b[2 * k] {
                        b[2 * k] = q[k] - pad;
                    }
                    if q[k] + pad > b[2 * k + 1] {
                        b[2 * k + 1] = q[k] + pad;
                    }
                }
            }
            let r = range.get_or_insert([b[0], b[1]]);
            if b[0] < r[0] {
                r[0] = b[0];
            }
            if b[1] > r[1] {
                r[1] = b[1];
            }
            limits.push(b);
        }
        let [low, high] = range.ok_or(EMPTY)?;
        let mut out = Cutter {
            axes,
            rows: (0..points.len()).collect(),
            points,
            flat,
            pieces: mesh.triangles().map(|t| vec![t]).collect(),
            limits,
            strips: vec![Vec::new(); STRIPS],
            start: low,
            width: (high - low) / STRIPS as f64,
        };
        for (i, b) in out.limits.iter().enumerate() {
            let (first, last) = (out.strip(b[0]), out.strip(b[1]));
            for s in out.strips.iter_mut().take(last + 1).skip(first) {
                s.push(i);
            }
        }
        Ok(out)
    }

    fn strip(&self, x: f64) -> usize {
        if self.width > 0. {
            // The cast saturates; below the start is strip 0.
            (((x - self.start) / self.width) as usize).min(STRIPS - 1)
        } else {
            0
        }
    }

    /// The input triangles whose limits meet the box of `p` and `q`, ascending.
    fn near(&self, p: V, q: V) -> Vec<usize> {
        let sort = |k: usize| if p[k] <= q[k] { (p[k], q[k]) } else { (q[k], p[k]) };
        let ((x0, x1), (y0, y1)) = (sort(0), sort(1));
        let strips = self.strips.iter().take(self.strip(x1) + 1).skip(self.strip(x0));
        let mut out: Vec<usize> = strips
            .flatten()
            .copied()
            .filter(|&i| self.limits.get(i).is_some_and(|b| b[0] <= x1 && b[1] >= x0 && b[2] <= y1 && b[3] >= y0))
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    fn pieces_of<'a>(&'a self, near: &'a [usize]) -> impl Iterator<Item = Tri> + 'a {
        near.iter().filter_map(|&i| self.pieces.get(i)).flatten().copied()
    }

    fn add(&mut self, p: V, flat: V, row: usize) -> u64 {
        self.points.push(p);
        self.flat.push(flat);
        self.rows.push(row);
        self.points.len() as u64 - 1
    }

    /// A vertex on edge `[a, b]` at the fraction `s` from `a`; `flat` when it is a corner of the curve.
    fn on_edge(&mut self, [a, b]: [u64; 2], s: f64, flat: Option<V>) -> Result<u64> {
        let (pa, pb) = (point(&self.points, a)?, point(&self.points, b)?);
        // From the nearer end, so that a vertex close to one keeps its digits.
        let p: V = if s <= 0.5 {
            std::array::from_fn(|k| pa[k] + s * (pb[k] - pa[k]))
        } else {
            std::array::from_fn(|k| pb[k] + (1. - s) * (pa[k] - pb[k]))
        };
        let row = *self.rows.get(if s <= 0.5 { a } else { b } as usize).ok_or(BAD)?;
        let flat = flat.unwrap_or_else(|| flatten(&self.axes, p));
        Ok(self.add(p, flat, row))
    }

    /// Splits the pieces of `near` at the new vertices of their edges.
    fn split(&mut self, near: &[usize], new: &BTreeMap<[u64; 2], u64>) -> Result<()> {
        if new.is_empty() {
            return Ok(());
        }
        for &i in near {
            let pieces = self.pieces.get(i).ok_or(BAD)?;
            let mut out = Vec::with_capacity(pieces.len());
            for &t in pieces {
                self.divide(t, new, &mut out)?;
            }
            *self.pieces.get_mut(i).ok_or(BAD)? = out;
        }
        Ok(())
    }

    fn divide(&self, t: Tri, new: &BTreeMap<[u64; 2], u64>, out: &mut Vec<Tri>) -> Result<()> {
        let cuts = sides(t).map(|[a, b, _]| new.get(&edge(a, b)).copied());
        let turned = |k: usize| [t[k], t[(k + 1) % 3], t[(k + 2) % 3]];
        match cuts.iter().flatten().count() {
            0 => out.push(t),
            1 => {
                let k = cuts.iter().position(Option::is_some).ok_or(BAD)?;
                let ([a, b, c], m) = (turned(k), cuts[k].ok_or(BAD)?);
                out.extend([[a, m, c], [m, b, c]]);
            }
            2 => {
                // The corner between the two cut edges.
                let k = (cuts.iter().position(Option::is_none).ok_or(BAD)? + 2) % 3;
                let [a, b, c] = turned(k);
                let (ab, ca) = (cuts[k].ok_or(BAD)?, cuts[(k + 2) % 3].ok_or(BAD)?);
                out.push([a, ab, ca]);
                let square = |p: u64, q: u64| -> Result<f64> {
                    let d = sub(point(&self.points, p)?, point(&self.points, q)?);
                    Ok(dot(d, d))
                };
                let (one, two) = (square(ab, c)?, square(b, ca)?);
                if one < two || (one == two && c < b) {
                    out.extend([[ab, b, c], [ab, c, ca]]);
                } else {
                    out.extend([[ab, b, ca], [b, c, ca]]);
                }
            }
            // A line meets at most two edges of a triangle between its corners.
            _ => return Err(BAD),
        }
        Ok(())
    }

    /// Makes a corner of the curve a vertex of all it falls on; the number of places.
    fn insert(&mut self, q: V) -> Result<usize> {
        let near = self.near(q, q);
        let mut places = BTreeSet::new();
        let mut on: BTreeMap<[u64; 2], f64> = BTreeMap::new();
        let mut within = Vec::new();
        for t in self.pieces_of(&near) {
            let f = [point(&self.flat, t[0])?, point(&self.flat, t[1])?, point(&self.flat, t[2])?];
            places.extend((0..3).filter(|&k| f[k] == q).map(|k| t[k]));
            let turns = [turn(f[0], f[1], q, 0, 1)?, turn(f[1], f[2], q, 0, 1)?, turn(f[2], f[0], q, 0, 1)?];
            if turns[0] != Equal && turns[0] == turns[1] && turns[1] == turns[2] {
                within.push((t, f));
                continue;
            }
            for k in 0..3 {
                let [a, b] = edge(t[k], t[(k + 1) % 3]);
                let (fa, fb) = (point(&self.flat, a)?, point(&self.flat, b)?);
                let axis = usize::from((fb[1] - fa[1]).abs() > (fb[0] - fa[0]).abs());
                let between = (fa[axis] < q[axis] && q[axis] < fb[axis]) || (fb[axis] < q[axis] && q[axis] < fa[axis]);
                if turns[k] == Equal && between {
                    on.insert([a, b], (q[axis] - fa[axis]) / (fb[axis] - fa[axis]));
                }
            }
        }
        let count = places.len() + on.len() + within.len();
        let mut new = BTreeMap::new();
        for (e, s) in on {
            new.insert(e, self.on_edge(e, s, Some(q))?);
        }
        let mut middle = BTreeMap::new();
        for (t, f) in within {
            let w = [1, 2, 0].map(|k: usize| {
                let (a, b) = (sub(f[k], q), sub(f[(k + 1) % 3], q));
                (a[0] * b[1] - a[1] * b[0]).abs()
            });
            let sum = (w[0] + w[1]) + w[2];
            let c = [point(&self.points, t[0])?, point(&self.points, t[1])?, point(&self.points, t[2])?];
            // Relative to the first corner, for the digits of a part far from the origin.
            let (ab, ac) = (sub(c[1], c[0]), sub(c[2], c[0]));
            let p = std::array::from_fn(|k| c[0][k] + (w[1] / sum * ab[k] + w[2] / sum * ac[k]));
            let heavy = (0..3).fold(0, |m, k| if w[k] > w[m] { k } else { m });
            let row = *self.rows.get(t[heavy] as usize).ok_or(BAD)?;
            middle.insert(t, self.add(p, q, row));
        }
        self.split(&near, &new)?;
        if !middle.is_empty() {
            for &i in &near {
                let list = self.pieces.get_mut(i).ok_or(BAD)?;
                *list = list
                    .iter()
                    .flat_map(|t| match middle.get(t) {
                        Some(&m) => vec![[t[0], t[1], m], [t[1], t[2], m], [t[2], t[0], m]],
                        None => vec![*t],
                    })
                    .collect();
            }
        }
        Ok(count)
    }

    /// Splits every edge that crosses the segment from `p` to `q`.
    fn trace(&mut self, p: V, q: V) -> Result<()> {
        let near = self.near(p, q);
        let mut crossed: BTreeMap<[u64; 2], f64> = BTreeMap::new();
        let d = sub(q, p);
        for t in self.pieces_of(&near) {
            for [a, b, _] in sides(t) {
                let [a, b] = edge(a, b);
                let (fa, fb) = (point(&self.flat, a)?, point(&self.flat, b)?);
                let across = |x: Ordering, y: Ordering| matches!((x, y), (Greater, Less) | (Less, Greater));
                if !crossed.contains_key(&[a, b])
                    && across(turn(p, q, fa, 0, 1)?, turn(p, q, fb, 0, 1)?)
                    && across(turn(fa, fb, p, 0, 1)?, turn(fa, fb, q, 0, 1)?)
                {
                    let off = |f: V| {
                        let r = sub(f, p);
                        (d[0] * r[1] - d[1] * r[0]).abs()
                    };
                    let (x, y) = (off(fa), off(fb));
                    // Both are zero only when rounding hides what the exact turns tell apart.
                    crossed.insert([a, b], if x + y > 0. { x / (x + y) } else { 0.5 });
                }
            }
        }
        let mut new = BTreeMap::new();
        for (e, s) in crossed {
            new.insert(e, self.on_edge(e, s, None)?);
        }
        self.split(&near, &new)
    }
}

/// Whether the closed polygon goes around `q`.
fn around(polygon: &[V], q: V) -> Result<bool> {
    let mut inside = false;
    for (p, r) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
        let up = r[1] > p[1];
        if (p[1] > q[1]) != (r[1] > q[1]) && turn(*p, *r, q, 0, 1)? == if up { Greater } else { Less } {
            inside = !inside;
        }
    }
    Ok(inside)
}

struct Cut<'a> {
    curve: &'a Curve,
    inside: bool,
}
impl OpParams for Cut<'_> {
    fn write(&self, w: &mut ParamsWriter) -> Result<()> {
        for (axis, x) in ["x", "y", "z"].iter().zip(self.curve.direction) {
            w.f64(&format!("direction_{axis}"), x)?;
        }
        // The record names the curve by the bytes of its corners; the journal has them all.
        let bytes: Vec<u8> = self.curve.corners.iter().flatten().flat_map(|v| (v + 0.).to_le_bytes()).collect();
        w.str("polyline", fid_kci::kci::sha256_digest(&bytes).as_str())?;
        w.str("side", if self.inside { "inside" } else { "outside" })
    }
}
struct CurveOp<'a>(&'a Work);
impl<'a> MeshOp for CurveOp<'a> {
    const ID: &'static str = "mesh.cut_curve@1";
    const DETERMINISM: Determinism = Determinism::D0;
    type Params = Cut<'a>;
    fn run(&self, inputs: &[VerifiedMeshView<'_>], _: &Cut<'a>, out: &mut MeshOpBuilder<'_, '_>) -> Result<()> {
        write(self.0, inputs, out)
    }
}

/// `mesh.cut_curve@1`: the kept parts and the number of layers cut. An empty part fails
/// `scan.mesh.empty_result`.
pub fn cut_curve(input: VerifiedMeshView<'_>, curve: &Curve, side: Side) -> Result<(Vec<MeshOpOutput>, usize)> {
    let mut c = Cutter::new(input.mesh(), curve.direction)?;
    let mut polygon: Vec<V> = curve.corners.iter().map(|&p| flatten(&c.axes, p)).collect();
    polygon.dedup();
    if polygon.first() == polygon.last() {
        polygon.pop();
    }
    if polygon.len() < 3 {
        return Err(BAD);
    }
    let mut layers = 0;
    for &q in &polygon {
        layers = layers.max(c.insert(q)?);
    }
    for (p, q) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
        c.trace(*p, *q)?;
    }
    let mut parts: [Vec<(Tri, u64)>; 2] = Default::default();
    for (pieces, source) in c.pieces.iter().zip(0..) {
        for &t in pieces {
            let f = [point(&c.flat, t[0])?, point(&c.flat, t[1])?, point(&c.flat, t[2])?];
            let centre = std::array::from_fn(|k| f[0][k] + ((f[1][k] - f[0][k]) + (f[2][k] - f[0][k])) / 3.);
            parts[usize::from(!around(&polygon, centre)?)].push((t, source));
        }
    }
    let mut out = Vec::new();
    for (part, inside) in parts.into_iter().zip([true, false]) {
        if side == (if inside { Side::Outside } else { Side::Inside }) {
            continue;
        }
        if part.is_empty() {
            return Err(EMPTY);
        }
        let work = compact(&c.points, &c.rows, part)?;
        out.push(Registered::new(CurveOp(&work))?.run(&[input], &Cut { curve, inside })?);
    }
    Ok((out, layers))
}

/// A boundary loop.
#[derive(Debug, Clone, PartialEq)]
pub struct Rim {
    /// Vertex numbers of the mesh, from the lowest, against the winding of the triangles.
    pub vertices: Vec<u64>,
    pub perimeter: f64,
}

/// The boundary loops of the triangles `kept` of `mesh` that have an edge which is not on the boundary
/// of the mesh itself, by their lowest vertex. Where loops touch, the walk goes to the lowest vertex.
pub fn new_rims(mesh: &Mesh, kept: &[bool]) -> Result<Vec<Rim>> {
    let count = |chosen: &dyn Fn(usize) -> bool| {
        let mut n: BTreeMap<[u64; 2], u32> = BTreeMap::new();
        for (_, t) in mesh.triangles().enumerate().filter(|(i, _)| chosen(*i)) {
            for [a, b, _] in sides(t) {
                *n.entry(edge(a, b)).or_insert(0) += 1;
            }
        }
        n
    };
    let is_kept = |i: usize| kept.get(i) == Some(&true);
    let (all, some) = (count(&|_| true), count(&is_kept));
    let mut next: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
    for (_, t) in mesh.triangles().enumerate().filter(|(i, _)| is_kept(*i)) {
        for [a, b, _] in sides(t) {
            if some.get(&edge(a, b)) == Some(&1) {
                next.entry(b).or_default().insert(a);
            }
        }
    }
    let points = vertices(mesh)?;
    let mut out = Vec::new();
    while let Some(first) = next.first_key_value().map(|(v, _)| *v) {
        let mut rim = Rim { vertices: Vec::new(), perimeter: 0. };
        let mut fresh = false;
        let mut at = first;
        loop {
            rim.vertices.push(at);
            let ends = next.get_mut(&at).ok_or(BAD)?;
            let to = ends.pop_first().ok_or(BAD)?;
            if ends.is_empty() {
                next.remove(&at);
            }
            rim.perimeter += norm(sub(point(&points, to)?, point(&points, at)?))?;
            fresh |= all.get(&edge(at, to)) != Some(&1);
            at = to;
            if at == first {
                break;
            }
        }
        if fresh {
            out.push(rim);
        }
    }
    Ok(out)
}
