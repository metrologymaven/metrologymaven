//! The lines of a nominal shape where a surface goes over smoothly into a much more curved one, as
//! where a rounding begins and ends (REQ-VIZ.RENDER.SHADE.MESH-012).
//!
//! The shape is a triangle mesh. From each edge that bends a little a way leads into both sides, across
//! the strips of the surface. A strip that stands on a curve has the direction of the curve at its
//! middle, however wide it is, so the turn between the middles of two strips divided by their distance
//! is the curvature. A line is drawn where four strips on one side agree about their curvature, the
//! other side is flat or another arc that is much flatter, and the edge itself turns by what both together
//! give: there the two surfaces are tangent. A chamfer, a curve that swings and noise fail one of the three.
//!
//! What cannot be told gives no line. That is so for a rounding of fewer than four steps, and for a
//! mesh that was measured.
use fid_view_state::draw::{cross, dot, sub, unit, NominalLine, Point};
use std::collections::HashMap;

/// An edge that bends by more is sharp and has a line of its own (30 degrees, and what rounding adds).
const SHARP: f64 = std::f64::consts::FRAC_PI_6 + 0.001;
/// A bend below this is flat (0.05 degrees).
const FLAT: f64 = 0.000_873;
/// The flatter side has less than this part of the curvature of the other one.
const CALM: f64 = 0.2;
/// The curvatures between four strips are the same up to this part.
const EVEN: f64 = 0.08;
/// The edge turns by what both sides give, up to this part.
const EXACT: f64 = 0.1;
/// A strip that is so many steps of the rounding wide is a flat by itself.
const WIDE: f64 = 2.;
/// In coarser steps than this (14 degrees) only an arc beside a flat is told from a curve that grows steadily.
const FINE: f64 = 0.244;
/// Where a way starts on its edge. In the middle it could meet a vertex of the next row exactly.
const START: f64 = 0.463;
/// A bend below this part of the largest one on a way does not part two strips: the diagonal of a
/// four-sided piece.
const PART: f64 = 0.25;
/// The triangles that a way crosses at most.
const MOST: usize = 24;
/// A line is at least so many steps of its rounding long. The triangles of a scan are about as long as
/// they are wide, so its chance finds are shorter.
const LONG: f64 = 5.;
/// Of so many edges found at most one may be in a short line that leads nowhere: many are the mark of
/// noise.
const SCRAPS: usize = 6;
/// Of the vertices with sharp edges at most one in `FEW` may have as many as `CROWD`. Each edge counts
/// from both sides.
const CROWD: u32 = 10;
const FEW: usize = 10;

/// The error of the bend between two strips, from the last decimal of the coordinates, is at most this part
/// of the bend. A larger one hides an arc, and makes one by chance.
const SURE: f64 = 0.03;

/// The last decimal of coordinates that were written with few of them, in millimetres or in inches; 0 where
/// they are finer than a billionth.
fn last_decimal(points: &[Point]) -> f64 {
    let some = || points.iter().flatten().copied().filter(|v| *v != 0.);
    let units = [1., 0.0254];
    let all = (0..=8).flat_map(|k| units.map(|unit| unit * 0.1_f64.powi(k)));
    // A number that was kept with fewer digits is still near a whole multiple.
    let mut fits = all.filter(|q| some().all(|v| (v / q - (v / q).round()).abs() < 0.02));
    fits.next().filter(|_| some().next().is_some()).unwrap_or(0.)
}

/// Beyond a border, or where a surface does not go on in one way only.
const NOTHING: u32 = u32::MAX;

struct Shape<'a> {
    at: &'a [Point],
    faces: Vec<[u32; 3]>,
    normals: Vec<Point>,
    /// The triangle beyond each edge of a triangle, or [`NOTHING`].
    beside: Vec<[u32; 3]>,
    /// By how much the coordinates were rounded.
    decimal: f64,
}

/// What a way finds on one side of an edge.
struct Side {
    /// Half the width of the first strip.
    half: f64,
    /// The curvatures between the strips that follow each other.
    curves: Vec<f64>,
}

/// The curvature of an arc, from those between four strips; none when they are not the same. How wide the
/// strips are does not matter. Beside the place where a surface swings over to the other side they grow from
/// strip to strip, and around a summit the second is larger than the others.
fn arc(all: &[f64; 3]) -> Option<f64> {
    let curve = all.iter().sum::<f64>() / 3.;
    (curve != 0. && all.iter().all(|c| (c - curve).abs() <= EVEN * curve.abs())).then_some(curve)
}

impl Shape<'_> {
    fn point(&self, i: u32) -> Point {
        self.at.get(i as usize).copied().unwrap_or([0.; 3])
    }
    fn normal(&self, face: u32) -> Point {
        self.normals.get(face as usize).copied().unwrap_or([0.; 3])
    }
    fn beside(&self, face: u32, edge: usize) -> Option<u32> {
        self.beside.get(face as usize)?.get(edge).copied().filter(|f| *f != NOTHING)
    }
    /// Finds the triangles beside each other. Two share an edge when they have it in opposite
    /// directions and no other triangle has it.
    fn join(&mut self) {
        let edges = |(face, &[a, b, c]): (u32, &[u32; 3])| {
            let edge = move |(k, a, b): (u32, u32, u32)| (a.min(b), a.max(b), face, k, a < b);
            [(0, a, b), (1, b, c), (2, c, a)].map(edge)
        };
        let mut all: Vec<_> = (0..).zip(&self.faces).flat_map(edges).collect();
        all.sort_unstable();
        self.beside = vec![[NOTHING; 3]; self.faces.len()];
        for same in all.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
            let &[one, two] = same else { continue };
            if one.4 == two.4 {
                continue;
            }
            for (at, other) in [(one, two), (two, one)] {
                let place = self.beside.get_mut(at.2 as usize).and_then(|b| b.get_mut(at.3 as usize));
                if let Some(place) = place {
                    *place = other.2;
                }
            }
        }
    }
    /// The angle between two triangles.
    fn bend(&self, a: u32, b: u32) -> f64 {
        let (n, m) = (self.normal(a), self.normal(b));
        let c = cross(n, m);
        dot(c, c).sqrt().atan2(dot(n, m))
    }

    /// Follows the surface from a point of an edge into a triangle. Gives the pieces of the way, each
    /// with its length and the angle that the surface has turned by there, and whether the last one is
    /// whole.
    fn way(&self, mut face: u32, mut edge: [u32; 2], mut p: Point, mut along: Point) -> (Vec<[f64; 2]>, bool) {
        let mut pieces = Vec::new();
        let (mut turn, mut largest, mut bends) = (0_f64, 0_f64, Vec::new());
        for _ in 0..MOST {
            let normal = self.normal(face);
            let Some(&[a, b, c]) = self.faces.get(face as usize) else { return (pieces, false) };
            let mut next: Option<(f64, usize, [u32; 2])> = None;
            for (k, e) in [[a, b], [b, c], [c, a]].into_iter().enumerate() {
                if e == edge || e == [edge[1], edge[0]] {
                    continue;
                }
                let (from, side) = (self.point(e[0]), sub(self.point(e[1]), self.point(e[0])));
                let across = cross(normal, side);
                let speed = dot(along, across);
                if speed == 0. {
                    continue;
                }
                let s = dot(sub(from, p), across) / speed;
                let hit: Point = std::array::from_fn(|k| p[k] + s * along[k]);
                let u = dot(sub(hit, from), side) / dot(side, side);
                if s > 0. && (-1e-6..=1. + 1e-6).contains(&u) && next.is_none_or(|(t, ..)| s < t) {
                    next = Some((s, k, e));
                }
            }
            let Some((s, k, e)) = next else { return (pieces, false) };
            pieces.push([s, turn]);
            let Some(other) = self.beside(face, k) else { return (pieces, true) };
            if self.bend(face, other) > SHARP {
                return (pieces, true);
            }
            let n = self.normal(other);
            let bend = dot(sub(n, normal), along).clamp(-1., 1.).asin();
            turn += bend;
            largest = largest.max(bend.abs());
            bends.push(bend.abs());
            // Four strips and the bend that ends the fourth.
            if largest > FLAT && bends.iter().filter(|b| **b >= PART * largest).count() > 4 {
                return (pieces, true);
            }
            for k in 0..3 {
                p[k] += s * along[k];
            }
            let lift = dot(along, n);
            along = unit(std::array::from_fn(|k| along[k] - lift * n[k]));
            (face, edge) = (other, e);
        }
        (pieces, false)
    }

    fn side(&self, face: u32, edge: [u32; 2], p: Point, along: Point) -> Option<Side> {
        let (pieces, whole) = self.way(face, edge, p, along);
        let bend = |w: &[[f64; 2]]| (w[1][1] - w[0][1]).abs();
        let largest = pieces.windows(2).map(bend).fold(FLAT, f64::max);
        // Strips: length, and length times turn. The turn of a strip is the mean of its pieces.
        let mut strips: Vec<[f64; 2]> = Vec::new();
        let mut before = f64::INFINITY;
        for [length, turn] in pieces {
            match strips.last_mut().filter(|_| (turn - before).abs() < PART * largest) {
                Some(strip) => {
                    strip[0] += length;
                    strip[1] += length * turn;
                }
                None => strips.push([length, length * turn]),
            }
            before = turn;
        }
        let half = strips.first()?[0] / 2.;
        // Of a strip that goes on the middle is not known.
        if !whole && strips.len() > 1 {
            strips.pop();
        }
        let between = |w: &[[f64; 2]]| 2. * (w[1][1] / w[1][0] - w[0][1] / w[0][0]) / (w[0][0] + w[1][0]);
        Some(Side { half, curves: strips.windows(2).map(between).collect() })
    }

    /// Whether a rounding begins or ends at an edge between two triangles: the width of its first strip.
    fn begins(&self, edge: [u32; 2], one: u32, other: u32) -> Option<f64> {
        if !(FLAT..=SHARP).contains(&self.bend(one, other)) {
            return None;
        }
        let [a, b] = edge.map(|i| self.point(i));
        let (side, start) = (unit(sub(b, a)), std::array::from_fn(|k| a[k] + (b[k] - a[k]) * START));
        let into = cross(self.normal(one), side);
        let out = cross(self.normal(other), side).map(|v| -v);
        // Where the surface is convex the turn is positive, from whichever side it is seen.
        let bend = dot(sub(self.normal(other), self.normal(one)), into.map(|v| -v)).clamp(-1., 1.).asin();
        let (x, y) = (self.side(one, edge, start, into)?, self.side(other, edge, start, out)?);
        let starts = |calm: &Side, turning: &Side| {
            let Some(curve) = turning.curves.first_chunk().and_then(arc) else { return false };
            // The direction of a strip is off by the last decimal over its width.
            let width = 2. * turning.half;
            if 1.5 * self.decimal / width > SURE * curve.abs() * width {
                return false;
            }
            // A curve with a flat beside it turns by half a step at the edge. The first strip of that side
            // can be the whole flat, with another rounding or nothing behind it, so it is taken by itself.
            // On one curve such a wide strip would make the edge turn by a whole step or more.
            let half = curve * turning.half;
            // Behind a flat there is nothing, or something as flat, or another arc, towards which it turns by
            // half a step too. Anything else is a curve that is flat in passing.
            let is_flat = match calm.curves.as_slice() {
                [] => true,
                [near, ..] if near.abs() < CALM / 2. * curve.abs() => true,
                // Many steps wide it is flat whatever is behind it, such as a lead chamfer.
                _ if calm.half >= WIDE * turning.half => true,
                [near, behind @ ..] => {
                    behind.first_chunk().and_then(arc).is_some_and(|far| near.abs() <= 0.6 * far.abs())
                }
            };
            if is_flat && calm.half >= turning.half && (bend - half).abs() <= EXACT * half.abs() {
                return true;
            }
            // Two arcs, in steps that are fine enough to tell them from a curve that grows steadily.
            let Some(flat) = calm.curves.first_chunk().and_then(arc) else { return false };
            let expected = half + flat * calm.half;
            2. * half.abs() <= FINE
                && flat.abs() < CALM * curve.abs()
                && (bend - expected).abs() <= EXACT * expected.abs()
        };
        let turning = if starts(&x, &y) {
            y
        } else if starts(&y, &x) {
            x
        } else {
            return None;
        };
        Some(2. * turning.half)
    }
}

/// The lines of a shape; none when it does not look like a designed one. `stop` is asked now and then,
/// and gives an end without a result.
pub fn transitions(points: &[Point], triangles: &[[u32; 3]], stop: &dyn Fn() -> bool) -> Option<Vec<NominalLine>> {
    // A crease can have a vertex for each side, so vertices are joined by place.
    let mut places = HashMap::with_capacity(points.len());
    let weld: Vec<u32> =
        points.iter().zip(0..).map(|(p, i)| *places.entry(p.map(|x| (x + 0.).to_bits())).or_insert(i)).collect();
    drop(places);
    let mut shape = Shape { at: points, faces: vec![], normals: vec![], beside: vec![], decimal: last_decimal(points) };
    for (i, t) in triangles.iter().enumerate() {
        if i % 4096 == 0 && stop() {
            return None;
        }
        let [Some(a), Some(b), Some(c)] = t.map(|i| weld.get(i as usize).copied()) else { return Some(Vec::new()) };
        let [p, q, r] = [a, b, c].map(|i| shape.point(i));
        let normal = unit(cross(sub(q, p), sub(r, p)));
        if normal == [0.; 3] || normal.iter().any(|v| !v.is_finite()) {
            continue;
        }
        shape.faces.push([a, b, c]);
        shape.normals.push(normal);
    }
    shape.join();
    let mut lines = Vec::new();
    // The sharp edges and borders at each vertex: there a line may end.
    let mut held = vec![0_u32; points.len()];
    for (one, face) in (0_u32..).zip(&shape.faces) {
        if one % 1024 == 0 && stop() {
            return None;
        }
        let &[a, b, c] = face;
        for (k, e) in [[a, b], [b, c], [c, a]].into_iter().enumerate() {
            let other = shape.beside(one, k);
            if other.is_none_or(|o| shape.bend(one, o) > SHARP) {
                for v in e {
                    if let Some(held) = held.get_mut(v as usize) {
                        *held += 1;
                    }
                }
            } else if let Some(o) = other.filter(|_| e[0] < e[1]) {
                if let Some(step) = shape.begins(e, one, o) {
                    let normal = unit(std::array::from_fn(|k| shape.normal(one)[k] + shape.normal(o)[k]));
                    let way = sub(shape.point(e[1]), shape.point(e[0]));
                    lines.push(Edge { ends: e, normal, steps: dot(way, way).sqrt() / step });
                }
            }
        }
    }
    // Edges of a shape meet in threes and fours. Where noise is as large as the triangles are, sharp ones
    // meet everywhere.
    let meet = |least: u32| held.iter().filter(|n| **n >= least).count();
    // Many that lead nowhere are the mark of noise, and then the others are chance as well.
    if meet(CROWD) * FEW > meet(1) || !keep_whole(&mut lines, &held) {
        return Some(Vec::new());
    }
    Some(lines.iter().map(|e| NominalLine { ends: e.ends.map(|v| shape.point(v)), normal: e.normal }).collect())
}

/// An edge of a line.
struct Edge {
    ends: [u32; 2],
    normal: Point,
    /// Its length in steps of the rounding.
    steps: f64,
}

/// Takes away the short lines. Returns whether few of them led nowhere.
fn keep_whole(lines: &mut Vec<Edge>, held: &[u32]) -> bool {
    // The lines at each vertex, and a vertex that it hangs together with; the last one stands for all.
    let mut at = HashMap::<u32, (u32, u32)>::new();
    fn root(at: &mut HashMap<u32, (u32, u32)>, mut v: u32) -> u32 {
        while let Some(&(_, up)) = at.get(&v).filter(|(_, up)| *up != v) {
            let next = at.get(&up).map_or(up, |a| a.1);
            if let Some(entry) = at.get_mut(&v) {
                entry.1 = next;
            }
            v = up;
        }
        v
    }
    for edge in lines.iter() {
        for v in edge.ends {
            at.entry(v).or_insert((0, v)).0 += 1;
        }
        let [a, b] = edge.ends.map(|v| root(&mut at, v));
        if let Some(entry) = at.get_mut(&a) {
            entry.1 = b;
        }
    }
    let is_held = |v: &u32| held.get(*v as usize).is_some_and(|n| *n > 0);
    let loose: Vec<u32> = at.iter().filter(|(v, (n, _))| *n == 1 && !is_held(v)).map(|(v, _)| *v).collect();
    let mut lengths = HashMap::<u32, f64>::new();
    for edge in lines.iter() {
        *lengths.entry(root(&mut at, edge.ends[0])).or_default() += edge.steps;
    }
    let is_short = |v: u32| lengths.get(&v).is_some_and(|n| *n < LONG);
    let scraps: std::collections::HashSet<u32> =
        loose.into_iter().map(|v| root(&mut at, v)).filter(|v| is_short(*v)).collect();
    let all = lines.len();
    let mut in_scraps = 0;
    lines.retain(|edge| {
        let line = root(&mut at, edge.ends[0]);
        in_scraps += usize::from(scraps.contains(&line));
        !is_short(line)
    });
    in_scraps * SCRAPS <= all
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    type Shape = (Vec<Point>, Vec<[u32; 3]>);

    /// A profile of (radius, height) turned around the axis, at the given angles.
    fn turned_at(profile: &[[f64; 2]], angles: &[f64]) -> Shape {
        let n = angles.len() as u32;
        let mut points = Vec::new();
        let mut faces = Vec::new();
        for (j, [r, z]) in (0..).zip(profile) {
            for (i, a) in (0..).zip(angles) {
                points.push([r * a.cos(), r * a.sin(), *z]);
                if j > 0 {
                    let [p, q] = [i, (i + 1) % n];
                    let at = |i: u32, j: u32| j * n + i;
                    faces.push([at(p, j - 1), at(q, j - 1), at(q, j)]);
                    faces.push([at(p, j - 1), at(q, j), at(p, j)]);
                }
            }
        }
        (points, faces)
    }
    fn turned(profile: &[[f64; 2]], n: u32) -> Shape {
        turned_at(profile, &(0..n).map(|i| TAU * f64::from(i) / f64::from(n)).collect::<Vec<_>>())
    }
    fn lines(shape: &Shape) -> Vec<NominalLine> {
        transitions(&shape.0, &shape.1, &|| false).unwrap()
    }
    /// A flange with a hub: flat from radius 60 to 32, a rounding of 4 in the given steps of its
    /// quarter, and the wall of the hub.
    fn hub_at(steps: &[f64]) -> Vec<[f64; 2]> {
        let round = steps.iter().map(|s| TAU / 4. * s).map(|a| [32. - 4. * a.sin(), 16. - 4. * a.cos()]);
        let flat = [[60., 0.], [60., 12.], [50., 12.], [40., 12.]];
        flat.into_iter().chain(round).chain([[28., 25.], [28., 40.]]).collect()
    }
    fn hub(steps: u32) -> Vec<[f64; 2]> {
        hub_at(&(0..=steps).map(|i| f64::from(i) / f64::from(steps)).collect::<Vec<_>>())
    }
    fn at(line: &NominalLine) -> [i64; 2] {
        let [x, y, z] = line.ends[0];
        [(x.hypot(y) * 1000.).round() as i64, (z * 1000.).round() as i64]
    }
    /// Numbers from 0 to 1 that are the same on every computer.
    fn chance() -> impl FnMut() -> f64 {
        let mut seed = 41_u32;
        move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f64::from(seed >> 16) / 65536.
        }
    }
    /// Angles around the circle in steps of these degrees, again and again.
    fn uneven(steps: &[f64]) -> Vec<f64> {
        let mut at = 0.;
        let next = |s: &f64| {
            let now = at;
            at += s;
            now
        };
        steps.iter().cycle().map(next).take_while(|a| *a < 359.99).map(f64::to_radians).collect()
    }

    #[test]
    fn a_rounding_has_a_line_at_its_beginning_and_its_end() {
        let ring = |all: &[NominalLine], r: i64, z: i64| all.iter().filter(|l| at(l) == [r, z]).count();
        for steps in [4, 5, 8, 30] {
            let all = lines(&turned(&hub(steps), 120));
            let rings = (ring(&all, 32_000, 12_000), ring(&all, 28_000, 16_000), all.len());
            assert_eq!(rings, (120, 120, 240), "{steps}");
            // The normals lead away from the material.
            let up = all.iter().filter(|l| at(l)[1] == 12_000);
            assert!(up.clone().all(|l| l.normal[2] > 0.9), "{:?}", up.clone().next());
        }
        // Uneven steps of the rounding, and of the turning.
        let all = lines(&turned_at(&hub_at(&[0., 0.1, 0.32, 0.4, 0.7, 0.85, 1.]), &uneven(&[4., 1., 2., 3.])));
        assert_eq!((ring(&all, 32_000, 12_000), ring(&all, 28_000, 16_000), all.len()), (144, 144, 288));
    }

    /// A profile in a plane, drawn out along y in rows, each moved by `stagger` of a step.
    fn drawn_out(profile: &[[f64; 2]], rows: u32, stagger: f64) -> Shape {
        let mut points = Vec::new();
        let mut faces = Vec::new();
        for (j, [x, z]) in (0_u32..).zip(profile) {
            for i in 0..rows {
                points.push([*x, 5. * (f64::from(i) + stagger * f64::from(j % 2)), *z]);
                if j > 0 && i > 0 {
                    let at = |i: u32, j: u32| j * rows + i;
                    let [a, b, c, d] = [at(i - 1, j - 1), at(i, j - 1), at(i, j), at(i - 1, j)];
                    // The shorter diagonal.
                    let both = if j % 2 == 1 { [[a, b, d], [b, c, d]] } else { [[a, b, c], [a, c, d]] };
                    faces.extend(both);
                }
            }
        }
        (points, faces)
    }
    /// The quarter of a circle from one direction to the next, in even steps.
    fn quarter(middle: [f64; 2], r: f64, from: f64, steps: u32) -> impl Iterator<Item = [f64; 2]> {
        let at = move |i: u32| from - TAU / 4. * f64::from(i) / f64::from(steps);
        (0..=steps).map(at).map(move |a| [middle[0] + r * a.cos(), middle[1] + r * a.sin()])
    }

    #[test]
    fn a_flat_between_two_roundings_has_a_line_at_each_end() {
        for (flat, steps) in [(8., 4), (8., 8), (50., 4), (50., 8), (200., 4), (200., 8)] {
            let left = quarter([4., 0.], 4., TAU / 2., steps);
            let right = quarter([4. + flat, 0.], 4., TAU / 4., steps);
            let block: Vec<_> = [[0., -30.]].into_iter().chain(left).chain(right).chain([[8. + flat, -30.]]).collect();
            for stagger in [0., 0.1, 0.5] {
                let mut at: Vec<_> = lines(&drawn_out(&block, 9, stagger)).iter().map(|l| l.ends[0][0]).collect();
                at.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
                at.sort_by(f64::total_cmp);
                at.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
                assert_eq!(at.len(), 4, "{flat} {steps} {stagger}: {at:?}");
            }
        }
        // The wall of a hub with a rounding at its foot and one at its top.
        let foot = (0..=8).map(|i| TAU / 32. * f64::from(i)).map(|a| [32. - 4. * a.sin(), 16. - 4. * a.cos()]);
        let top = quarter([24., 36.], 4., 0., 8).map(|[x, z]| [x, 72. - z]);
        let profile: Vec<_> = [[60., 0.], [60., 12.]].into_iter().chain(foot).chain(top).chain([[5., 40.]]).collect();
        let mut rings: Vec<_> = lines(&turned(&profile, 60)).iter().map(at).collect();
        rings.sort_unstable();
        rings.dedup();
        assert_eq!(rings, [[24_000, 40_000], [28_000, 16_000], [28_000, 36_000], [32_000, 12_000]]);
    }

    #[test]
    fn a_wall_that_ends_in_a_chamfer_has_its_lines() {
        for wall in [2., 5., 10., 20., 40.] {
            for degrees in [10_f64, 15., 20., 29.] {
                let a = degrees.to_radians();
                let mut profile = hub(8);
                profile.truncate(profile.len() - 2);
                profile.push([28., 16. + wall]);
                profile.push([28. - 2. * a.sin(), 16. + wall + 2. * a.cos()]);
                profile.push([10., 16. + wall + 2. * a.cos()]);
                let all = lines(&turned(&profile, 120));
                assert_eq!(all.len(), 240, "{wall} {degrees}");
            }
        }
    }

    #[test]
    fn a_line_with_a_gap_takes_nothing_else_with_it() {
        // Beside one step the flat is cut away, so that there the line cannot be told.
        for (steps, round) in [(48, 4), (16, 5)] {
            let mut profile = hub(round);
            profile.insert(4, [34., 12.]);
            let (points, mut faces) = turned(&profile, steps);
            faces.retain(|f| !f.iter().all(|&i| (4..=5).contains(&(i / steps)) && i % steps < 2));
            let all = lines(&(points, faces));
            let ring = |r: i64| all.iter().filter(|l| at(l)[0] == r).count();
            assert_eq!(ring(28_000), steps as usize, "the other ring is whole");
            assert!(ring(32_000) + 2 >= steps as usize, "{}", ring(32_000));
        }
    }

    #[test]
    fn a_surface_that_swings_has_none() {
        // Extrusions through points where the curvature changes its sign, in even steps at several phases.
        for steps in [12, 16, 20, 30, 48, 90, 200] {
            for phase in [0., 0.25, 0.5, 0.75] {
                let at = |i: u32| (f64::from(i) + phase) / f64::from(steps);
                for height in [1., 3., 8., 20.] {
                    let sine: Vec<_> = (0..=2 * steps).map(at).map(|t| [100. * t, height * (TAU * t).sin()]).collect();
                    assert_eq!(lines(&drawn_out(&sine, 9, 0.)).len(), 0, "sine {steps} {phase} {height}");
                }
                let bezier = |t: f64| {
                    let u = 1. - t;
                    [150. * u * u * t + 150. * u * t * t + 100. * t * t * t, 60. * u * t * t + 20. * t * t * t]
                };
                let curve: Vec<_> = (0..steps).map(at).map(bezier).collect();
                assert_eq!(lines(&drawn_out(&curve, 9, 0.)).len(), 0, "bezier {steps} {phase}");
            }
        }
        // The same sine in strips as wide as their height above the chord allows.
        for chord in [0.01, 0.02, 0.05, 0.1, 0.2] {
            for height in [1., 3., 8.] {
                for start in 0..8 {
                    let at = |x: f64| [x, height * (TAU * x / 100.).sin()];
                    let mut x = f64::from(start) * 1.3;
                    let mut profile = vec![at(x)];
                    while x < 200. {
                        let mut to = x + 0.1;
                        let off = |to: f64| {
                            let ([a, b], [c, d]) = (at(x), at(to));
                            (1..8).map(|k| at(x + (to - x) * f64::from(k) / 8.)).fold(0_f64, |m, [e, f]| {
                                m.max(((e - a) * (d - b) - (f - b) * (c - a)).abs() / (c - a).hypot(d - b))
                            })
                        };
                        while to < 200. && off(to + 0.1) <= chord {
                            to += 0.1;
                        }
                        x = to;
                        profile.push(at(x));
                    }
                    assert_eq!(lines(&drawn_out(&profile, 9, 0.)).len(), 0, "{chord} {height} {start}");
                }
            }
        }
        // Free forms on a grid, and balls stretched to four times their length.
        for (n, height) in [(60_u32, 3.), (60, 8.), (100, 8.), (100, 20.), (40, 12.)] {
            let mut points = Vec::new();
            let mut faces = Vec::new();
            for y in 0..n {
                for x in 0..n {
                    let [u, v] = [x, y].map(|i| 100. * f64::from(i) / f64::from(n));
                    points.push([u, v, height * ((u / 16. + 0.3).sin() + 0.6 * (v / 21.).cos())]);
                    if x > 0 && y > 0 {
                        let i = y * n + x;
                        faces.extend([[i - n - 1, i - n, i], [i - n - 1, i, i - 1]]);
                    }
                }
            }
            assert_eq!(lines(&(points, faces)).len(), 0, "{n} {height}");
        }
        for n in [16, 24, 36, 60] {
            for long in [2., 4., 0.3] {
                let ball: Vec<_> = (0..=n)
                    .map(|i| TAU / 2. * f64::from(i) / f64::from(n))
                    .map(|a| [20. * a.sin(), -20. * long * a.cos()])
                    .collect();
                assert_eq!(lines(&turned(&ball, n)).len(), 0, "{n} {long}");
            }
        }
    }

    /// The same shape in a file with so many decimals.
    fn rounded(mut shape: Shape, decimals: i32) -> Shape {
        let to = 10_f64.powi(decimals);
        shape.0.iter_mut().flatten().for_each(|v| *v = (*v * to).round() / to);
        shape
    }

    #[test]
    fn coordinates_that_were_rounded_give_none_by_chance() {
        for steps in [40, 50, 80, 120, 160] {
            for size in [5., 20., 60.] {
                let along = |f: &dyn Fn(f64) -> [f64; 2]| -> Vec<[f64; 2]> {
                    (0..=steps).map(|i| f(f64::from(i) / f64::from(steps))).collect()
                };
                let involute = along(&|t| {
                    let t = 0.05 + 1.15 * t;
                    [size * (t.cos() + t * t.sin()), size * (t.sin() - t * t.cos())]
                });
                let blend = along(&|t| {
                    let up = t * t * t * (10. - 15. * t + 6. * t * t);
                    [2. * size * t, size * up]
                });
                let bezier = along(&|t| {
                    let u = 1. - t;
                    [size * (3. * u * t * t + 2. * t * t * t), size * (3. * u * u * t + 1.5 * u * t * t)]
                });
                for (k, profile) in [involute, blend, bezier].iter().enumerate() {
                    for decimals in [2, 3, 4, 12] {
                        let shape = rounded(drawn_out(profile, 7, 0.), decimals);
                        assert_eq!(lines(&shape).len(), 0, "{k}: {steps} {size} {decimals}");
                    }
                }
            }
        }
        // Where the steps are large against the last decimal, everything is found.
        for (steps, decimals) in [(8, 3), (16, 4), (30, 5)] {
            let all = lines(&rounded(turned(&hub(steps), 120), decimals));
            assert_eq!(all.len(), 240, "{steps} {decimals}");
        }
    }

    #[test]
    fn a_curve_that_swings_back_has_none() {
        for a in [2., 3., 4., 5., 6., 8.] {
            for steps in 8..60 {
                for phase in [0., 0.33, 0.5, 0.8] {
                    let at = |i: u32| 2. * TAU * (f64::from(i) + phase) / f64::from(steps);
                    let profile: Vec<_> =
                        (0..steps).map(at).map(|t| [10. * t - a * t.sin(), 10. - a * t.cos()]).collect();
                    assert_eq!(lines(&drawn_out(&profile, 7, 0.)).len(), 0, "{a} {steps} {phase}");
                }
            }
        }
    }

    /// A box with rounded edges and the corners of a ball: a ball of r whose eight parts are moved apart.
    fn rounded_box(half: [f64; 3], r: f64, steps: u32) -> Shape {
        let n = 4 * steps + 4;
        let around = |i: u32| {
            let (part, step) = ((i % n) / (steps + 1), (i % n) % (steps + 1));
            let a = TAU / 4. * (f64::from(part) + f64::from(step) / f64::from(steps));
            let [sx, sy] = [[1., 1.], [-1., 1.], [-1., -1.], [1., -1.]][part as usize];
            (a, sx * (half[0] - r), sy * (half[1] - r))
        };
        let mut points = Vec::new();
        let mut faces = Vec::new();
        for j in 0..2 * steps + 2 {
            let (part, step) = (j / (steps + 1), j % (steps + 1));
            let b = TAU / 4. * (f64::from(part) - 1. + f64::from(step) / f64::from(steps));
            let z = (half[2] - r) * if part == 0 { -1. } else { 1. };
            for i in 0..n {
                let (a, x, y) = around(i);
                points.push([x + r * b.cos() * a.cos(), y + r * b.cos() * a.sin(), z + r * b.sin()]);
                if j > 0 {
                    let at = |i: u32, j: u32| j * n + i % n;
                    faces.push([at(i, j - 1), at(i + 1, j - 1), at(i + 1, j)]);
                    faces.push([at(i, j - 1), at(i + 1, j), at(i, j)]);
                }
            }
        }
        // The top and the bottom: the ring of the pole is a rectangle there.
        let corner = |part: u32, j: u32| j * n + part * (steps + 1);
        let last = 2 * steps + 1;
        faces.push([corner(0, 0), corner(2, 0), corner(1, 0)]);
        faces.push([corner(0, 0), corner(3, 0), corner(2, 0)]);
        faces.push([corner(0, last), corner(1, last), corner(2, last)]);
        faces.push([corner(0, last), corner(2, last), corner(3, last)]);
        for p in points.iter_mut().flatten() {
            *p = (*p * 1e9).round() / 1e9;
        }
        (points, faces)
    }

    #[test]
    fn a_rounded_box_has_the_lines_of_its_edges() {
        for steps in [4, 5, 6, 8, 10, 16] {
            let shape = rounded_box([30., 20., 10.], 4., steps);
            let all = lines(&shape);
            // Each of the twelve edges has two straight lines along it, of its whole length.
            let along = |k: usize, length: f64| {
                all.iter().filter(|l| ((l.ends[0][k] - l.ends[1][k]).abs() - length).abs() < 1e-6).count()
            };
            let straight = [along(0, 52.), along(1, 32.), along(2, 12.)];
            assert_eq!(straight, [8, 8, 8], "{steps}: {}", all.len());
            // Beside another shape it takes none of its lines.
            let (mut points, mut faces) = shape;
            let first = points.len() as u32;
            let (more, theirs) = turned(&hub(8), 48);
            points.extend(more.iter().map(|p| [p[0] + 200., p[1], p[2]]));
            faces.extend(theirs.iter().map(|f| f.map(|i| i + first)));
            assert_eq!(lines(&(points, faces)).len(), all.len() + 96, "{steps}");
        }
    }

    #[test]
    fn a_curvature_that_grows_steadily_begins_nowhere() {
        let parabola = [-26.25, -16.25, -8.25, -2.75, 2.75, 8.25, 16.25, 26.25].map(|x: f64| [x, x * x / 20.]);
        assert_eq!(lines(&drawn_out(&parabola, 9, 0.)).len(), 0);
        // Half an ellipse of 50 by 5, each strip as wide as its angle and its height above the chord allow.
        let at = |t: f64| [50. * t.cos(), 5. * t.sin()];
        let turn = |t: f64| (50. * t.sin()).atan2(-5. * t.cos());
        for tolerance in [5_f64, 8., 10., 12., 15., 18., 20., 25.] {
            for chord in [0.02, 0.05, 0.1, 0.3, 1.] {
                for start in 0..18 {
                    let mut t = f64::from(start) * 0.004;
                    let mut profile = vec![at(t)];
                    while t < TAU / 2. {
                        let mut to = t;
                        loop {
                            let next = to + 0.0005;
                            let ([a, b], [c, d], [e, f]) = (at(t), at(next), at((t + next) / 2.));
                            let off = ((e - a) * (d - b) - (f - b) * (c - a)).abs() / (c - a).hypot(d - b);
                            if next - t > 0.001
                                && (off > chord || (turn(next) - turn(t)).abs() > tolerance.to_radians())
                            {
                                break;
                            }
                            to = next;
                            if to > TAU / 2. {
                                break;
                            }
                        }
                        t = to;
                        profile.push(at(t));
                    }
                    let n = lines(&drawn_out(&profile, 4, 0.)).len();
                    assert_eq!(n, 0, "{tolerance} {chord} {start}");
                }
            }
        }
    }

    #[test]
    fn a_flat_curve_goes_over_into_a_narrow_one() {
        // A dome of radius 60 with a rounding of 5 at its rim, in steps of the same angle.
        let dome = (1..=10).map(|i| (3. * f64::from(i)).to_radians()).map(|a| [60. * a.sin(), 60. * a.cos()]);
        let (a, r) = (30_f64.to_radians(), 55.);
        let middle = [r * a.sin(), r * a.cos()];
        let rim = (11..=30).map(|i| (3. * f64::from(i)).to_radians());
        let rim = rim.map(|a| [middle[0] + 5. * a.sin(), middle[1] + 5. * a.cos()]);
        let end = [[middle[0] + 5., 30.], [middle[0] + 5., 10.]];
        let profile: Vec<_> = dome.chain(rim).chain(end).rev().collect();
        let all = lines(&turned(&profile, 90));
        assert_eq!(all.len(), 180, "where the dome ends and where the rim does");
    }

    #[test]
    fn a_shape_without_a_rounding_has_none() {
        // Sharp edges, a cone, a ball and a tube have nothing that begins smoothly.
        let sharp = [[60., 0.], [60., 12.], [28., 12.], [28., 40.]];
        let cone = [[60., 0.], [50., 20.], [40., 40.]];
        let ball: Vec<_> =
            (1..60).map(|i| TAU / 120. * f64::from(i)).map(|a| [30. * a.sin(), -30. * a.cos()]).collect();
        let tube = [[30., 0.], [30., 10.], [30., 50.]];
        // Chamfers of two and three facets, whose bends are like those of a rounding.
        let bent = |bends: &[f64], lengths: &[f64]| {
            let (mut p, mut a) = ([10., 0.], 0_f64);
            let mut all = vec![p];
            for (i, l) in lengths.iter().enumerate() {
                p = [p[0] + l * a.cos(), p[1] + l * a.sin()];
                all.push(p);
                a += bends.get(i).copied().unwrap_or_default().to_radians();
            }
            all
        };
        let two = bent(&[10., 20.], &[20., 1., 20.]);
        let three = bent(&[10., 20., 10.], &[20., 1., 3., 20.]);
        let steps = [vec![4.], vec![8., 1., 4., 2.], vec![3., 9., 1.], vec![1., 1., 1., 20.], vec![6., 0.5, 0.5]];
        for (k, profile) in [&sharp[..], &cone, &ball, &tube, &two, &three].into_iter().enumerate() {
            for steps in &steps {
                assert_eq!(lines(&turned_at(profile, &uneven(steps))).len(), 0, "shape {k}, steps {steps:?}");
            }
        }
        let none = |points: &[Point]| transitions(points, &[[0, 1, 2]], &|| false).unwrap().is_empty();
        assert!(
            none(&[])
                && none(&[[0.; 3]])
                && none(&[[0.; 3]; 3])
                && transitions(&[], &[], &|| false).unwrap().is_empty()
        );
    }

    #[test]
    fn a_surface_that_breaks_off_is_not_taken_for_flat() {
        // A tube without some of its strips: at each border the last strips are followed by nothing.
        for steps in [vec![4.], vec![4., 4., 8.], vec![8., 1., 4., 2.]] {
            let (points, faces) = turned_at(&[[30., 0.], [30., 10.], [30., 50.]], &uneven(&steps));
            let kept = |gap: usize| faces.iter().enumerate().filter(move |(i, _)| (i / 2) % gap != 0).map(|(_, f)| *f);
            for gap in 2..9 {
                let shape = (points.clone(), kept(gap).collect());
                assert_eq!(lines(&shape).len(), 0, "{steps:?} without each {gap}");
            }
        }
    }

    #[test]
    fn a_measured_shape_has_none_rather_than_a_guess() {
        // From a fraction of a micrometre up to as much as the points are apart, on a part of 120 mm.
        for size in [0.003, 0.01, 0.03, 0.1, 0.3, 1.] {
            let (mut points, faces) = turned(&hub(30), 240);
            let mut chance = chance();
            for v in points.iter_mut().flatten() {
                *v += 2. * size * (chance() - 0.5);
            }
            assert_eq!(lines(&(points, faces)).len(), 0, "{size}");
        }
        // A dense grid over a wavy surface, as a scanner gives it.
        for size in [0.003, 0.006, 0.01, 0.02, 0.05, 0.1, 0.2, 0.4, 0.8] {
            let mut chance = chance();
            let n = 200_u32;
            let mut points = Vec::new();
            let mut faces = Vec::new();
            for y in 0..n {
                for x in 0..n {
                    let (u, v) = (f64::from(x), f64::from(y));
                    points.push([u, v, 5. * (u / 30.).sin() + 3. * (v / 17.).cos() + 2. * size * (chance() - 0.5)]);
                    if x > 0 && y > 0 {
                        let i = y * n + x;
                        faces.push([i - n - 1, i - n, i]);
                        faces.push([i - n - 1, i, i - 1]);
                    }
                }
            }
            let n = lines(&(points, faces)).len();
            assert_eq!(n, 0, "{size}");
        }
    }
}
