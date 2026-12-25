//! Acceptance tests of `KRN.CONS.DERIV.SECT.MESH`. The expected points come from
//! `fixtures/cons/make_sect_mesh_fixtures.py`, which works with exact fractions and does not use this
//! crate. The digest is pinned, so another target that gives other bits fails the same test.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_construct::contract::{ConstructError, UndefinedReason};
use fid_construct::deriv_sect::{cut_mesh, cut_mesh_view, MeshView, SectionParams, SectionPlane, SectionResult};
use fid_num::pred::{plane_side, Sign};
use fid_num::rng::{shuffle, Address, Cursor};
use std::collections::{BTreeMap, BTreeSet};

const CASES: &str = include_str!("../../../fixtures/cons/sect-mesh-v1/cases.txt");

type V3 = [f64; 3];

struct Case {
    name: String,
    plane: SectionPlane,
    vertices: Vec<V3>,
    triangles: Vec<[u64; 3]>,
    branches: Vec<(bool, Vec<V3>)>,
}

fn params() -> SectionParams {
    SectionParams::from_construct_params(&SectionParams::default_construct_params().unwrap(), 1.).unwrap()
}
fn threes<T: Copy + Default>(text: &str, read: impl Fn(&str) -> T) -> Vec<[T; 3]> {
    text.split(' ').map(read).collect::<Vec<T>>().chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect()
}
fn hex(s: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(s, 16).unwrap())
}
fn cases() -> Vec<Case> {
    let mut out: Vec<Case> = Vec::new();
    for line in CASES.lines().filter(|l| !l.starts_with('#')) {
        let (kind, rest) = line.split_once('\t').unwrap_or((line, ""));
        if kind == "case" {
            let plane = SectionPlane::new([0.; 3], [0., 0., 1.], None).unwrap();
            let name = rest.to_string();
            out.push(Case { name, plane, vertices: Vec::new(), triangles: Vec::new(), branches: Vec::new() });
            continue;
        }
        let c = out.last_mut().unwrap();
        match kind {
            "plane" => {
                let p = threes(rest, hex);
                c.plane = SectionPlane::new(p[0], p[1], None).unwrap();
                // These cases depend on the last bits of the normal.
                assert!(!c.name.starts_with("rounds") || c.plane.normal() == p[1]);
            }
            "vertices" => c.vertices = threes(rest, hex),
            "triangles" => c.triangles = threes(rest, |s| s.parse().unwrap()),
            "misses" => {}
            _ => c.branches.push((kind == "closed", threes(rest, |s| s.parse().unwrap()))),
        }
    }
    out
}
fn cut(vertices: &[V3], triangles: &[[u64; 3]], plane: &SectionPlane) -> Result<SectionResult, ConstructError> {
    cut_mesh_view(&MeshView { vertices, triangles }, plane, &params())
}
fn misses(r: &Result<SectionResult, ConstructError>) -> bool {
    matches!(r, Err(ConstructError::Undefined { reason: UndefinedReason::PlaneMissesSurface }))
}
fn residual(plane: &SectionPlane, p: V3) -> f64 {
    plane.distance(p).unwrap().abs()
}
fn area(uv: &[[f64; 2]]) -> f64 {
    let next = uv.iter().cycle().skip(1);
    uv.iter().zip(next).map(|(a, b)| a[0] * b[1] - a[1] * b[0]).sum::<f64>() / 2.
}

#[test]
fn the_fixture_is_reproduced() {
    for c in cases() {
        let r = cut(&c.vertices, &c.triangles, &c.plane);
        if c.branches.is_empty() {
            assert!(misses(&r), "{}: {r:?}", c.name);
            continue;
        }
        let r = r.unwrap();
        assert_eq!(r.branches.len(), c.branches.len(), "{}", c.name);
        for (got, (closed, want)) in r.branches.iter().zip(&c.branches) {
            assert_eq!(got.closed, *closed, "{}", c.name);
            let near = |p: &V3, q: &V3, limit: f64| (0..3).all(|k| (p[k] - q[k]).abs() <= limit);
            if c.name.starts_with("rounds") {
                // Points a few roundings apart, whose order in the plane is not decided by their values.
                assert!(want.iter().all(|q| got.xyz.iter().any(|p| near(p, q, 1e-15))), "{}", c.name);
                assert!(got.xyz.iter().all(|p| want.iter().any(|q| near(p, q, 1e-15))), "{}", c.name);
            } else {
                assert_eq!(got.xyz.len(), want.len(), "{}", c.name);
                assert!(got.xyz.iter().zip(want).all(|(p, q)| near(p, q, 1e-16)), "{}", c.name);
            }
            for p in &got.xyz {
                assert!(residual(&c.plane, *p) <= 1e-15, "{}", c.name);
            }
        }
    }
}

#[test]
fn the_cube_has_its_exact_outline() {
    let c = cases().remove(0);
    let r = cut(&c.vertices, &c.triangles, &c.plane).unwrap();
    let [branch] = &r.branches[..] else { panic!() };
    // The triangles split four faces of the cube, but the plane passes six edges and ends of diagonals.
    let corners = (0..branch.uv.len()).filter(|&i| {
        let n = branch.uv.len();
        let (a, b, c) = (branch.uv[(i + n - 1) % n], branch.uv[i], branch.uv[(i + 1) % n]);
        ((b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0])).abs() > 1e-9
    });
    assert_eq!(corners.count(), 6);
    assert!((area(&branch.uv) - 1.3125e-2).abs() <= 1e-14);
    assert!([0., 0.025, 0.1].iter().zip(branch.xyz[0]).all(|(a, b)| (a - b).abs() <= 1e-15));
}

/// Pinned: equal on every target.
const DIGEST: &str = "sha256:c406285b0e8138e0b15bd304540d7cd418618127952d5923244cc56e3dd40d1c";

#[test]
fn the_bits_are_pinned() {
    let mut all = Vec::new();
    for c in cases().iter().filter(|c| !c.branches.is_empty()) {
        all.extend(cut(&c.vertices, &c.triangles, &c.plane).unwrap().canonical_bytes());
    }
    assert_eq!(fid_kci::kci::sha256_digest(&all).to_string(), DIGEST);
}

/// The surface of random cells of a grid, all with the same winding, and the number of cells per side.
/// Vertices at the corners of cells are shared, so cells that touch along an edge give junctions.
fn cells(rng: &mut Cursor, n: usize, share: f64) -> (Vec<V3>, Vec<[u64; 3]>) {
    let full: Vec<bool> = (0..n * n * n).map(|_| rng.uniform_f64() < share).collect();
    let is = |c: [i64; 3]| {
        let size = i64::try_from(n).unwrap();
        c.iter().all(|x| (0..size).contains(x)) && full[usize::try_from(c[0] + size * (c[1] + size * c[2])).unwrap()]
    };
    let mut number: BTreeMap<[i64; 3], u64> = BTreeMap::new();
    let mut triangles = Vec::new();
    for i in 0..n * n * n {
        let c = [i % n, i / n % n, i / n / n].map(|x| i64::try_from(x).unwrap());
        for k in (0..3).filter(|_| is(c)) {
            for up in [0, 1] {
                let mut beyond = c;
                beyond[k] += 2 * up - 1;
                if is(beyond) {
                    continue;
                }
                let corner = |a: i64, b: i64| {
                    let mut v = c;
                    v[k] += up;
                    v[(k + 1) % 3] += a;
                    v[(k + 2) % 3] += b;
                    v
                };
                let mut q = [corner(0, 0), corner(1, 0), corner(1, 1), corner(0, 1)].map(|v| {
                    let next = number.len() as u64;
                    *number.entry(v).or_insert(next)
                });
                if up == 0 {
                    q.reverse();
                }
                triangles.push([q[0], q[1], q[2]]);
                triangles.push([q[0], q[2], q[3]]);
            }
        }
    }
    let mut vertices = vec![[0.; 3]; number.len()];
    number.iter().for_each(|(v, i)| vertices[usize::try_from(*i).unwrap()] = v.map(|x| x as f64 * CELL));
    (vertices, triangles)
}
fn shuffled<T: Copy>(rng: &mut Cursor, items: &[T]) -> Vec<T> {
    let mut items = items.to_vec();
    shuffle(&mut items, rng).unwrap();
    items
}
type Bits = [u64; 3];
fn bits(p: &V3) -> Bits {
    p.map(f64::to_bits)
}
fn segments(r: &SectionResult) -> Vec<(Bits, Bits, u64)> {
    let mut out = Vec::new();
    for b in &r.branches {
        let next = b.xyz.iter().cycle().skip(1);
        for ((p, q), source) in b.xyz.iter().zip(next).zip(&b.source_ids) {
            let (p, q) = (bits(p), bits(q));
            out.push(if p < q { (p, q, *source) } else { (q, p, *source) });
        }
    }
    out.sort_unstable();
    out
}

/// The size of a cell: a power of two, so that the grid points of a plane are exactly in it.
const CELL: f64 = 1. / 64.;

/// Planes through grid points, along grid planes and anywhere.
fn planes(rng: &mut Cursor, n: usize) -> Vec<SectionPlane> {
    let mid = |rng: &mut Cursor| (rng.uniform_f64() * n as f64).floor() * CELL;
    let mut out = Vec::new();
    for normal in [[0., 0., 1.], [0., -1., 0.], [1., 1., 0.], [1., 1., 1.], [-1., 0., 1.]] {
        let o = [mid(rng), mid(rng), mid(rng)];
        out.push(SectionPlane::new(o, normal, None).unwrap());
    }
    for _ in 0..3 {
        let normal = [0; 3].map(|_| rng.uniform_f64() - 0.5);
        let o = [0; 3].map(|_| rng.uniform_f64() * CELL * n as f64);
        out.push(SectionPlane::new(o, normal, None).unwrap());
    }
    out
}

#[test]
fn every_crossed_triangle_is_there_once_and_the_numbering_does_not_matter() {
    let mut rng = Cursor::new(Address { seed: 11, stream: 0 }, 0);
    let mut junctions = 0;
    for round in 0..40 {
        let (vertices, triangles) = cells(&mut rng, 5, [0.1, 0.3, 0.6][round % 3]);
        for plane in planes(&mut rng, 5) {
            let r = cut(&vertices, &triangles, &plane);
            let at = |i: u64| vertices[usize::try_from(i).unwrap()];
            let negative = |i: u64| plane_side(plane.origin(), plane.normal(), at(i)).unwrap() == Sign::Neg;
            let on = |i: u64| plane_side(plane.origin(), plane.normal(), at(i)).unwrap() == Sign::Zero;
            // The segments expected, named by the crossed edges or the vertex in the plane.
            let mut expected: BTreeMap<Vec<Vec<u64>>, u64> = BTreeMap::new();
            for (t, tri) in (0..).zip(&triangles) {
                let mut ends = BTreeSet::new();
                for k in 0..3 {
                    let (a, b) = (tri[k], tri[(k + 1) % 3]);
                    if negative(a) != negative(b) {
                        ends.insert(if on(a) {
                            vec![a]
                        } else if on(b) {
                            vec![b]
                        } else {
                            vec![a.min(b), a.max(b)]
                        });
                    }
                }
                if ends.len() == 2 {
                    expected.entry(ends.into_iter().collect()).or_insert(t);
                }
            }
            if expected.is_empty() {
                assert!(misses(&r));
                continue;
            }
            let r = r.unwrap();
            let found = segments(&r);
            assert_eq!(found.len(), expected.len());
            let mut sources: Vec<u64> = found.iter().map(|s| s.2).collect();
            let mut wanted: Vec<u64> = expected.values().copied().collect();
            sources.sort_unstable();
            wanted.sort_unstable();
            assert_eq!(sources, wanted);
            let mut degree: BTreeMap<Bits, usize> = BTreeMap::new();
            for (a, b, _) in &found {
                *degree.entry(*a).or_default() += 1;
                *degree.entry(*b).or_default() += 1;
            }
            junctions += degree.values().filter(|d| **d > 2).count();
            let odd: BTreeSet<Bits> = degree.iter().filter(|(_, d)| **d % 2 == 1).map(|(p, _)| *p).collect();
            for b in &r.branches {
                let once: BTreeSet<Bits> = b.xyz.iter().map(bits).collect();
                assert_eq!(once.len(), b.xyz.len(), "a branch passes a point twice");
                assert!(b.xyz.iter().all(|p| residual(&plane, *p) <= 1e-16));
                if b.closed {
                    assert!(area(&b.uv) > 0.);
                } else {
                    assert!(odd.contains(&bits(&b.xyz[0])) && odd.contains(&bits(b.xyz.last().unwrap())));
                }
            }
            let first_open = r.branches.iter().position(|b| !b.closed).unwrap_or(r.branches.len());
            assert!(r.branches[first_open..].iter().all(|b| !b.closed));

            // Other vertex numbers and another first corner: the same bytes.
            let order = shuffled(&mut rng, &(0..vertices.len()).collect::<Vec<_>>());
            let mut renumbered = vec![0; vertices.len()];
            order.iter().enumerate().for_each(|(new, old)| renumbered[*old] = new as u64);
            let moved: Vec<V3> = order.iter().map(|i| vertices[*i]).collect();
            let turned = |t: &[u64; 3]| {
                let t = t.map(|i| renumbered[usize::try_from(i).unwrap()]);
                [t[1], t[2], t[0]]
            };
            let again = cut(&moved, &triangles.iter().map(turned).collect::<Vec<_>>(), &plane).unwrap();
            assert_eq!(again.canonical_bytes(), r.canonical_bytes());

            // Another order of the triangles: the same curves, whose sources are the moved triangles.
            let order = shuffled(&mut rng, &(0..triangles.len()).collect::<Vec<_>>());
            let mixed: Vec<[u64; 3]> = order.iter().map(|i| triangles[*i]).collect();
            let mut again = cut(&vertices, &mixed, &plane).unwrap();
            for (b, was) in again.branches.iter_mut().zip(&r.branches) {
                for (i, old) in b.source_ids.iter_mut().zip(&was.source_ids) {
                    // Where two triangles have the segment, the other one may now come first.
                    let now = order[usize::try_from(*i).unwrap()] as u64;
                    let key = expected.iter().find(|(_, t)| *t == old).unwrap().0;
                    let tri = triangles[usize::try_from(now).unwrap()];
                    assert!(key.iter().flatten().all(|v| tri.contains(v)));
                    *i = *old;
                }
            }
            assert_eq!(again.canonical_bytes(), r.canonical_bytes());
        }
    }
    assert!(junctions > 100, "{junctions}");
}

#[test]
fn triangles_that_share_no_vertices_give_the_same_curves() {
    for c in cases().into_iter().filter(|c| !c.branches.is_empty()) {
        let vertices: Vec<V3> =
            c.triangles.iter().flatten().map(|i| c.vertices[usize::try_from(*i).unwrap()]).collect();
        let triangles: Vec<[u64; 3]> = (0..c.triangles.len() as u64).map(|t| [3 * t, 3 * t + 1, 3 * t + 2]).collect();
        let (one, other) =
            (cut(&c.vertices, &c.triangles, &c.plane).unwrap(), cut(&vertices, &triangles, &c.plane).unwrap());
        assert_eq!(one.canonical_bytes(), other.canonical_bytes(), "{}", c.name);
    }
}

/// Unit boxes at the places of `at` on the corners of one grid. Boxes that touch share the vertices, and
/// each has the wall between them.
fn boxes(at: &[[u64; 2]]) -> (Vec<V3>, Vec<[u64; 3]>) {
    let corner = |i: u64| [(i % 4) as f64, (i / 4 % 4) as f64, (i / 16) as f64];
    let quads = |[x, y]: [u64; 2]| {
        let c = |a: u64, b: u64, z: u64| x + a + 4 * (y + b) + 16 * z;
        let (l, r) =
            ([c(0, 0, 0), c(0, 0, 1), c(0, 1, 1), c(0, 1, 0)], [c(1, 0, 0), c(1, 1, 0), c(1, 1, 1), c(1, 0, 1)]);
        let (f, b) =
            ([c(0, 0, 0), c(1, 0, 0), c(1, 0, 1), c(0, 0, 1)], [c(0, 1, 0), c(0, 1, 1), c(1, 1, 1), c(1, 1, 0)]);
        let (d, u) =
            ([c(0, 0, 0), c(0, 1, 0), c(1, 1, 0), c(1, 0, 0)], [c(0, 0, 1), c(1, 0, 1), c(1, 1, 1), c(0, 1, 1)]);
        [l, r, f, b, d, u].into_iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]])
    };
    ((0..32).map(corner).collect(), at.iter().flat_map(|p| quads(*p)).collect())
}

/// Each body keeps its outline in every orientation, with shared vertices or without.
#[test]
fn touching_bodies_keep_their_own_outlines() {
    let mut rng = Cursor::new(Address { seed: 8, stream: 0 }, 0);
    let mut turned = || {
        let mut v = || [0; 3].map(|_| rng.uniform_f64() - 0.5);
        let unit = |p: V3| p.map(|x| x / (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt());
        let cross = |a: V3, b: V3| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        let x = unit(v());
        let z = unit(cross(x, v()));
        (x, cross(z, x), z)
    };
    let groups: [&[[u64; 2]]; 5] = [
        &[[0, 0], [1, 0]],
        &[[0, 0], [1, 0], [0, 1]],
        &[[0, 0], [1, 0], [0, 1], [1, 1]],
        &[[0, 0], [1, 0], [2, 0]],
        &[[0, 0], [1, 1]],
    ];
    for group in groups {
        let (vertices, triangles) = boxes(group);
        for case in 0..100 {
            let (x, y, z) = if case == 0 { ([1., 0., 0.], [0., 1., 0.], [0., 0., 1.]) } else { turned() };
            let moved = |p: &V3| [0, 1, 2].map(|k| p[0] * x[k] + p[1] * y[k] + p[2] * z[k]);
            let level = [0.5, 0.4, 0.6][case % 3];
            let plane = SectionPlane::new(moved(&[0.3, 0.7, level]), z, None).unwrap();
            let turned: Vec<V3> = vertices.iter().map(moved).collect();
            let apart: Vec<V3> = triangles.iter().flatten().map(|i| turned[*i as usize]).collect();
            let single: Vec<[u64; 3]> = (0..triangles.len() as u64).map(|t| [3 * t, 3 * t + 1, 3 * t + 2]).collect();
            for r in [cut(&turned, &triangles, &plane).unwrap(), cut(&apart, &single, &plane).unwrap()] {
                assert_eq!(r.branches.len(), group.len(), "{group:?} {case}");
                assert!(r.branches.iter().all(|b| b.closed && (area(&b.uv) - 1.).abs() < 1e-14), "{group:?} {case}");
            }
            if case == 0 {
                // The same triangles a second time change nothing.
                let twice = [&triangles[..], &triangles[..]].concat();
                assert_eq!(cut(&turned, &twice, &plane).unwrap(), cut(&turned, &triangles, &plane).unwrap());
            }
        }
    }
}

/// One triangle that is turned over does not open the outline.
#[test]
fn a_flipped_triangle_does_not_break_an_outline() {
    let (vertices, triangles) = boxes(&[[0, 0]]);
    let plane = SectionPlane::new([0.3, 0.7, 0.5], [0.2, 0.1, 1.], None).unwrap();
    for t in 0..triangles.len() {
        let mut triangles = triangles.clone();
        triangles[t].swap(0, 1);
        let r = cut(&vertices, &triangles, &plane).unwrap();
        assert!(r.branches.len() == 1 && r.branches[0].closed, "{t}");
    }
}

/// The ridge of a roof in the plane: two triangles below the plane end on each of its edges.
#[test]
fn a_ridge_is_one_line() {
    let vertices =
        [[0., 0., 0.], [1., 0., 0.], [2., 0., 0.], [0., 1., -1.], [2., 1., -1.], [0., -1., -1.], [2., -1., -1.]];
    let triangles = [[0, 1, 3], [1, 2, 4], [1, 4, 3], [1, 0, 5], [2, 1, 6], [1, 5, 6]];
    let plane = SectionPlane::new([0.; 3], [0., 0., 1.], None).unwrap();
    let r = cut(&vertices, &triangles, &plane).unwrap();
    assert_eq!((r.branches.len(), &r.branches[0].xyz[..]), (1, &vertices[..3]));
    assert!(!r.branches[0].closed);
}

#[test]
fn an_element_mesh_and_plain_slices_agree() {
    use fid_geo_types::{FrameRef, Mesh};
    for c in cases() {
        let mesh = Mesh::from_points(FrameRef::from_bytes([1; 16]), &c.vertices, &c.triangles).unwrap();
        assert_eq!(cut_mesh(&mesh, &c.plane, &params()), cut(&c.vertices, &c.triangles, &c.plane), "{}", c.name);
    }
}

#[test]
fn bad_meshes_are_refused() {
    let plane = SectionPlane::new([0., 0., 0.5], [0., 0., 1.], None).unwrap();
    let good = [[0., 0., 0.], [1., 0., 0.], [0., 0., 1.]];
    assert!(cut(&good, &[[0, 1, 2]], &plane).is_ok());
    for bad in [f64::NAN, f64::INFINITY] {
        assert!(matches!(cut(&[good[0], good[1], [0., bad, 1.]], &[[0, 1, 2]], &plane), Err(ConstructError::Num(_))));
    }
    for index in [3, u64::from(u32::MAX) + 1, u64::MAX] {
        let r = cut(&good, &[[0, 1, index]], &plane);
        assert!(matches!(r, Err(ConstructError::InvalidParams { field: "triangles" })), "{r:?}");
    }
    assert!(misses(&cut(&good, &[], &plane)) && misses(&cut(&[], &[], &plane)));
}

/// A ball of 200 000 triangles; prints the time.
#[test]
#[ignore = "timing"]
fn a_large_mesh_is_cut_quickly() {
    let (rings, n) = (316, 316);
    let at = |i: usize, k: usize| {
        let (a, b) = (std::f64::consts::PI * i as f64 / rings as f64, std::f64::consts::TAU * k as f64 / n as f64);
        [a.sin() * b.cos(), a.sin() * b.sin(), a.cos()]
    };
    let vertices: Vec<V3> = (0..=rings).flat_map(|i| (0..n).map(move |k| at(i, k))).collect();
    let id = |i: usize, k: usize| (i * n + k % n) as u64;
    let triangles: Vec<[u64; 3]> = (0..rings)
        .flat_map(|i| {
            (0..n).flat_map(move |k| {
                [[id(i, k), id(i + 1, k), id(i + 1, k + 1)], [id(i, k), id(i + 1, k + 1), id(i, k + 1)]]
            })
        })
        .collect();
    let plane = SectionPlane::new([0.1, 0., 0.], [1., 2., 2.], None).unwrap();
    let start = std::time::Instant::now();
    let r = cut(&vertices, &triangles, &plane).unwrap();
    println!("{} triangles, {} points: {:?}", triangles.len(), r.branches[0].uv.len(), start.elapsed());
}
