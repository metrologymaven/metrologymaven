//! One surface of a mesh whose file splits it. Many files give each triangle, or each side of a part, vertices of
//! its own. By the numbers of its vertices such a mesh is full of borders, and a border has no inside: a point in
//! the material beside one would be taken for a point outside. [`joined`] finds the vertices that are one corner of
//! one surface. It compares places exactly, moves nothing and changes no mesh.
//!
//! Sorted vectors and a table that is only looked up, in the order of the vertices: deterministic (D0).
use fid_geo_types::Mesh;

/// What [`joined`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Joined {
    /// For each vertex the first one that is the same corner of the surface.
    pub same: Vec<u32>,
    /// Edges, by the first vertices of their ends, at a place where the loose edges of several surfaces meet, and it
    /// cannot be told which of them belong together: loose triangles of bodies that touch with a whole side, for
    /// example. They have one triangle, or more than two where their ends were joined on the way of other edges.
    /// They are no borders, but which side of them is inside is not known. Sorted.
    pub doubtful: Vec<(u32, u32)>,
    /// Whether any vertex is the same as another.
    pub split: bool,
}
impl Joined {
    /// Whether the numbers of the vertices alone give the surface other borders than it has.
    pub fn in_pieces(&self) -> bool {
        self.split || !self.doubtful.is_empty()
    }
}

/// So many vertices of other places are passed at most to find one in the table; a file made to fill one end of it
/// is sorted instead.
const MOST_PASSED: usize = 256;

/// The same as [`places`] by sorting, which takes as long for every file.
fn sorted_places(mesh: &Mesh, n: u32) -> Option<Vec<u32>> {
    let key = |i: u32| mesh.vertex(u64::from(i)).map(|p| p.map(|x| (x + 0.).to_bits()));
    let mut order: Vec<([u64; 3], u32)> = Vec::with_capacity(n as usize);
    for i in 0..n {
        order.push((key(i)?, i));
    }
    order.sort_unstable();
    let mut first = vec![0; n as usize];
    for run in order.chunk_by(|x, y| x.0 == y.0) {
        let start = run.first()?.1;
        for (_, i) in run {
            *first.get_mut(*i as usize)? = start;
        }
    }
    Some(first)
}

/// The first vertex at the place of each, so that triangles that share no vertex by number are joined.
pub fn places(mesh: &Mesh) -> Option<Vec<u32>> {
    let n = u32::try_from(mesh.vertex_count()).ok().filter(|n| *n < u32::MAX / 4)?;
    let size = (n as usize * 2).next_power_of_two().max(16);
    let mut slots = vec![u32::MAX; size];
    let mut first = Vec::with_capacity(n as usize);
    for i in 0..n {
        let bits = mesh.vertex(u64::from(i))?.map(|x| (x + 0.).to_bits());
        let mixed = bits.iter().fold(0u64, |h, b| (h ^ b).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29));
        let mut at = (mixed ^ (mixed >> 32)) as usize & (size - 1);
        let mut passed = 0;
        first.push(loop {
            passed += 1;
            if passed > MOST_PASSED {
                return sorted_places(mesh, n);
            }
            let slot = slots.get_mut(at)?;
            if *slot == u32::MAX {
                *slot = i;
                break i;
            }
            if mesh.vertex(u64::from(*slot))?.map(|x| (x + 0.).to_bits()) == bits {
                break *slot;
            }
            at = (at + 1) & (size - 1);
        });
    }
    Some(first)
}

fn root(parent: &mut [u32], mut i: u32) -> u32 {
    while let Some(&up) = parent.get(i as usize).filter(|up| **up != i) {
        let next = parent.get(up as usize).copied().unwrap_or(up);
        if let Some(p) = parent.get_mut(i as usize) {
            *p = next;
        }
        i = next;
    }
    i
}

/// An edge of a triangle, kept with its lower end: its higher end, and the triangle twice, plus one when the
/// triangle runs along it from the higher end to the lower one.
type Edge = (u32, u32);

/// The edges of all triangles, in one group for each lower end and sorted within it. Gives where each group ends.
fn edges<I: Iterator<Item = (u32, [u32; 3])>>(first: &[u32], corners: impl Fn() -> I) -> Option<(Vec<Edge>, Vec<u32>)> {
    let of = |[a, b, c]: [u32; 3]| [(a, b), (b, c), (c, a)];
    // How many begin at each vertex, then where the next one of each goes.
    let mut place = vec![0u32; first.len()];
    for (x, y) in corners().flat_map(|(_, c)| of(c)) {
        *place.get_mut(x.min(y) as usize)? += 1;
    }
    let mut sum = 0u32;
    for p in &mut place {
        sum = sum.checked_add(std::mem::replace(p, sum))?;
    }
    let mut edges = vec![(0, 0); sum as usize];
    for (t, c) in corners() {
        for (x, y) in of(c) {
            let at = place.get_mut(x.min(y) as usize)?;
            *edges.get_mut(*at as usize)? = (x.max(y), 2 * t + u32::from(x > y));
            *at += 1;
        }
    }
    let mut start = 0;
    for end in &place {
        edges.get_mut(start..*end as usize)?.sort_unstable();
        start = *end as usize;
    }
    Some((edges, place))
}
/// Which vertex stands for each: one for all those that are the same corner of one surface. Vertices at one place
/// are the same when that joins two loose edges, as at a seam or between triangles that share no vertex. Bodies
/// that only touch each other stay apart. `None` for a mesh of more vertices or triangles than it can count.
pub fn joined(mesh: &Mesh) -> Option<Joined> {
    let first = places(mesh)?;
    if first.iter().zip(0u32..).all(|(first, i)| *first == i) {
        return Some(Joined { same: first, doubtful: Vec::new(), split: false });
    }
    let count = u32::try_from(mesh.triangle_count()).ok().filter(|n| *n < u32::MAX / 6)?;
    let faces: Vec<[u32; 3]> = mesh.triangles().map(|t| t.map(|v| v as u32)).collect();
    let place = |v: u32| first.get(v as usize).copied();
    let corners = || {
        let whole = |[a, b, c]: &[u32; 3]| a != b && b != c && c != a;
        let at = move |t: &[u32; 3]| Some([place(t[0])?, place(t[1])?, place(t[2])?]).filter(whole);
        (0..count).zip(&faces).filter_map(move |(i, t)| Some((i, at(t)?)))
    };
    let (edges, ends) = edges(&first, corners)?;
    let mut same: Vec<u32> = (0..first.len() as u32).collect();
    let mut shell: Vec<u32> = (0..count).collect();
    let unite = |parent: &mut [u32], x: u32, y: u32| {
        let (x, y) = (root(parent, x), root(parent, y));
        if let Some(p) = parent.get_mut(x.max(y) as usize) {
            *p = x.min(y);
        }
    };
    // The two vertices of the file at the ends of an edge at these places, and the triangle.
    type Loose = (u32, u32, u32);
    let mut crowded: Vec<(u32, u32)> = Vec::new();
    let mut loose: Vec<Loose> = Vec::new();
    let mut start = 0;
    for (low, end) in (0u32..).zip(&ends) {
        for group in edges.get(start..*end as usize)?.chunk_by(|x, y| x.0 == y.0) {
            loose_edges(low, group, &faces, place, &mut loose, |x, y| unite(&mut shell, x, y));
            if let [x, y] = loose.as_slice() {
                unite(&mut same, x.0, y.0);
                unite(&mut same, x.1, y.1);
                unite(&mut shell, x.2, y.2);
            } else if loose.len() > 2 {
                crowded.push((low, start as u32));
            }
            start += group.len();
        }
    }
    // Where more loose edges meet, the two of one body belong together. Of the others it cannot be told.
    let mut doubtful = Vec::new();
    for (low, start) in crowded {
        let group = edges.get(start as usize..)?.chunk_by(|x, y| x.0 == y.0).next()?;
        loose_edges(low, group, &faces, place, &mut loose, |_, _| ());
        for e in &mut loose {
            // The triangle is not needed any more, but its body.
            e.2 = root(&mut shell, e.2);
        }
        loose.sort_unstable_by_key(|e| e.2);
        let pairs = loose.chunk_by(|x, y| x.2 == y.2).filter(|own| own.len() == 2).count();
        let single = loose.len() - 2 * pairs == 1;
        for own in loose.chunk_by(|x, y| x.2 == y.2) {
            match own {
                [x, y] => {
                    unite(&mut same, x.0, y.0);
                    unite(&mut same, x.1, y.1);
                }
                // A border beside bodies that are closed there.
                _ if single => {}
                _ => doubtful.extend(own.iter().map(|e| (e.0.min(e.1), e.0.max(e.1)))),
            }
        }
    }
    let mut same: Vec<u32> = (0..first.len() as u32).map(|v| root(&mut same, v)).collect();
    // A triangle with two corners at one place joins nothing. Its corners belong to the surface that is there.
    let mut real = vec![false; first.len()];
    for v in corners().filter_map(|(t, _)| faces.get(t as usize)).flatten() {
        *real.get_mut(*v as usize)? = true;
    }
    let mut surface: Vec<Option<u32>> = vec![None; first.len()];
    for ((v, place), _) in same.iter().zip(&first).zip(&real).filter(|(_, real)| **real) {
        surface.get_mut(*place as usize)?.get_or_insert(*v);
    }
    let flat = faces.iter().filter(|t| t.iter().any(|v| real.get(*v as usize) == Some(&false))).flatten();
    for v in flat {
        if real.get(*v as usize) == Some(&false) {
            let at = *first.get(*v as usize)?;
            *same.get_mut(*v as usize)? = surface.get(at as usize).copied()?.unwrap_or(at);
        }
    }
    for (a, b) in &mut doubtful {
        let (x, y) = (*same.get(*a as usize)?, *same.get(*b as usize)?);
        (*a, *b) = (x.min(y), x.max(y));
    }
    // Loose edges that ended up as one with others, because their neighbours joined their ends.
    let mut start = 0;
    let mut here: Vec<((u32, u32), (u32, u32))> = Vec::new();
    for (low, end) in (0u32..).zip(&ends) {
        for group in edges.get(start..*end as usize)?.chunk_by(|x, y| x.0 == y.0) {
            start += group.len();
            if group.len() < 3 {
                continue;
            }
            here.clear();
            for (high, x) in group {
                let t = faces.get((x / 2) as usize)?;
                let of = |p: u32| t.iter().copied().find(|v| place(*v) == Some(p));
                let (a, b) = (of(low)?, of(*high)?);
                let (x, y) = (*same.get(a as usize)?, *same.get(b as usize)?);
                here.push(((x.min(y), x.max(y)), (a, b)));
            }
            here.sort_unstable();
            for one in here.chunk_by(|x, y| x.0 == y.0) {
                // An edge that has more than two triangles by the numbers of the file is what the file says it is.
                let by_file = one.chunk_by(|x, y| x.1 == y.1).any(|own| own.len() > 2);
                if one.len() > 2 && !by_file {
                    doubtful.extend(one.first().map(|e| e.0));
                }
            }
        }
    }
    doubtful.sort_unstable();
    doubtful.dedup();
    let split = same.iter().zip(0u32..).any(|(s, i)| *s != i);
    Some(Joined { same, doubtful, split })
}

/// The edges of `group`, which begin at the place `low`, that no other triangle shares by the numbers of the file.
/// Gives the triangles of the others in pairs to `shared`.
fn loose_edges(
    low: u32,
    group: &[Edge],
    faces: &[[u32; 3]],
    place: impl Fn(u32) -> Option<u32>,
    loose: &mut Vec<(u32, u32, u32)>,
    mut shared: impl FnMut(u32, u32),
) {
    loose.clear();
    loose.extend(group.iter().filter_map(|(high, x)| {
        let t = faces.get((x / 2) as usize)?;
        let at = |p: u32| t.iter().copied().find(|v| place(*v) == Some(p));
        Some((at(low)?, at(*high)?, x / 2))
    }));
    loose.sort_unstable();
    let same = |x: &(u32, u32, u32), y: &(u32, u32, u32)| (x.0, x.1) == (y.0, y.1);
    let mut single = 0;
    let mut start = 0;
    while let Some(first) = loose.get(start).copied() {
        let mut end = start + 1;
        while let Some(next) = loose.get(end).filter(|e| same(&first, e)) {
            shared(first.2, next.2);
            end += 1;
        }
        if end == start + 1 {
            if let Some(slot) = loose.get_mut(single) {
                *slot = first;
            }
            single += 1;
        }
        start = end;
    }
    loose.truncate(single);
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    use fid_geo_types::FrameRef;

    type V3 = [f64; 3];
    type Faces = Vec<[V3; 3]>;

    /// The cube of side 1 at `low`, each side of 2 by 2 squares.
    fn cube(low: V3) -> Faces {
        cube_of(low, 2)
    }
    /// The same with `n` by `n` squares.
    fn cube_of(low: V3, n: usize) -> Faces {
        let mut out = Vec::new();
        for axis in 0..3 {
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            for (top, i, j) in (0..2 * n * n).map(|k| (k / n / n, k / n % n, k % n)) {
                let at = |i: usize, j: usize| {
                    let mut p = low;
                    p[axis] += top as f64;
                    p[u] += i as f64 / n as f64;
                    p[v] += j as f64 / n as f64;
                    p
                };
                let [a, b, c, d] = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
                out.extend(if top == 1 { [[a, b, c], [a, c, d]] } else { [[a, c, b], [a, d, c]] });
            }
        }
        out
    }
    /// Each group of triangles with vertices of its own, shared within it.
    fn grouped<'a>(groups: impl IntoIterator<Item = &'a [[V3; 3]]>) -> Mesh {
        let (mut points, mut faces): (Vec<V3>, Vec<[u64; 3]>) = (Vec::new(), Vec::new());
        for g in groups {
            let start = points.len();
            for t in g {
                faces.push(t.map(|p| {
                    let known = points[start..].iter().position(|q| *q == p);
                    if known.is_none() {
                        points.push(p);
                    }
                    known.map_or(points.len() - 1, |k| start + k) as u64
                }));
            }
        }
        Mesh::from_points(FrameRef::from_bytes([1; 16]), &points, &faces).unwrap()
    }
    /// How many corners the surface has, and the doubtful edges.
    fn of(m: &Mesh) -> (usize, usize) {
        let j = joined(m).unwrap();
        (j.same.iter().zip(0u32..).filter(|(s, i)| **s == *i).count(), j.doubtful.len())
    }

    #[test]
    fn a_split_surface_is_joined() {
        let one = cube([0.; 3]);
        for size in [48, 8, 5, 2, 1] {
            let m = grouped(one.chunks(size));
            assert_eq!(of(&m), (26, 0), "{size}");
            assert_eq!(joined(&m).unwrap().split, size < 48);
        }
        // A border stays one, and a reversed triangle stays part of the surface.
        assert_eq!(of(&grouped(one[..20].chunks(1))), of(&grouped([&one[..20]])));
        let mut turned = one;
        turned[5].swap(0, 1);
        assert_eq!(of(&grouped(turned.chunks(1))), (26, 0));
    }

    /// The sign of a point depends on the surface and not on how its file splits it.
    #[test]
    fn a_split_surface_has_an_inside() {
        use crate::{mesh::MeshTarget, sign::SignTarget};
        use fid_geo_index::PrimitiveBvh;
        let signed = |m: &Mesh, p: V3| {
            let all: Vec<u64> = (0..m.triangle_count()).collect();
            let bvh = PrimitiveBvh::build(m, &all, 1).unwrap();
            let target = SignTarget::of_surface(MeshTarget::new(m, &bvh).unwrap()).unwrap();
            let s = target.signed_distance(p).unwrap();
            s.sign_defined().then_some(s.distance)
        };
        let one = cube([0.; 3]);
        // Over the middle of a triangle, a diagonal, an edge between two sides and a corner; inside and outside.
        let over = [[0.1, 0.2], [0.25, 0.25], [0.3, 0.], [0., 0.]];
        for size in [48, 8, 2, 1] {
            let m = grouped(one.chunks(size));
            for [x, y] in over {
                assert!(signed(&m, [x + 0.001, y + 0.001, 0.99]).unwrap() < 0., "{size} {x} {y}");
                assert!(signed(&m, [x, y, 1.01]).unwrap() > 0., "{size} {x} {y}");
            }
        }
        // Beside a body that touches it with a whole side it has all its values, but for those at the contact.
        let both: Faces = one.iter().copied().chain(cube([1., 0., 0.])).collect();
        let m = grouped(both.chunks(1));
        for [x, y] in over {
            let inside = signed(&m, [x + 0.001, y + 0.001, 0.99]);
            assert!(inside.is_some_and(|d| d < 0.), "{x} {y} {inside:?}");
        }
        assert_eq!(signed(&m, [1., 0.3, 1.01]), None);
        let apart = grouped([&both[..48], &both[48..]]);
        assert!(signed(&apart, [0.98, 0.3, 0.99]).unwrap() < 0.);
        // Inside of the one is outside of the other.
        assert_eq!(signed(&apart, [0.99, 0.3, 0.9]), None);
    }

    /// Parts that touch along an edge, in a file that gives every plane vertices of its own.
    #[test]
    fn only_the_edge_where_parts_touch_is_doubtful() {
        let both: Faces = cube_of([0.; 3], 1).into_iter().chain(cube_of([1., 1., 0.], 1)).collect();
        let plane = |t: &[V3; 3]| {
            let k = (0..3).find(|k| t[0][*k] == t[1][*k] && t[1][*k] == t[2][*k]).unwrap();
            (k, (t[0][k] * 2.) as i32)
        };
        let mut planes: Vec<((usize, i32), Faces)> = Vec::new();
        for t in &both {
            match planes.iter_mut().find(|p| p.0 == plane(t)) {
                Some(p) => p.1.push(*t),
                None => planes.push((plane(t), vec![*t])),
            }
        }
        let m = grouped(planes.iter().map(|p| p.1.as_slice()));
        assert!(!joined(&m).unwrap().doubtful.is_empty());
        let normals = crate::sign::PseudoNormals::of_surface(&m).unwrap();
        // Every triangle has a side, and only the edge where they touch has none.
        assert!((0..m.triangle_count()).all(|t| normals.triangle(t) == Some(None)));
        assert_eq!(normals.edges().iter().filter(|e| e.feature.status.is_some()).count(), 1);
    }

    #[test]
    fn the_table_and_sorting_find_the_same() {
        let points: Vec<V3> = (0..3000).map(|i: i32| [f64::from(i % 37), f64::from(i % 11) * -0., 0.1]).collect();
        let faces: Vec<[u64; 3]> = (0..1000).map(|t| [3 * t, 3 * t + 1, 3 * t + 2]).collect();
        let m = Mesh::from_points(FrameRef::from_bytes([1; 16]), &points, &faces).unwrap();
        assert_eq!(places(&m), sorted_places(&m, 3000));
    }

    #[test]
    fn a_triangle_without_area_belongs_to_the_surface_there() {
        let mut one = cube([0.; 3]);
        let [a, b, _] = one[7];
        one.extend([[a, a, a], [a, a, b], [b, a, b]]);
        assert_eq!(of(&grouped(one.chunks(1))), (26, 0));
        // Nothing else is there.
        assert_eq!(of(&grouped([&[[[5.; 3]; 3]][..]; 2])), (1, 0));
    }

    #[test]
    fn bodies_that_touch_stay_apart() {
        let one = cube([0.; 3]);
        for (x, told) in [([1., 1., 1.], true), ([1., 1., 0.], true), ([1., 0., 0.], false), ([0.; 3], false)] {
            let other = cube(x);
            let both: Faces = one.iter().chain(&other).copied().collect();
            assert_eq!(of(&grouped([&one[..], &other[..]])), (52, 0), "{x:?}");
            // Of triangles that share nothing a corner and an edge can be told, and a side cannot.
            let (corners, doubtful) = of(&grouped(both.chunks(1)));
            assert_eq!((corners == 52, doubtful == 0), (told, told), "{x:?}: {corners} {doubtful}");
        }
    }
}
