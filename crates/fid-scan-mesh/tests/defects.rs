//! Acceptance tests of SCAN.MESHOP.REPAIR.DETECT and FIXTOPO on planted defects and against an
//! integer oracle that shares no code with the detector.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_geo_types::{FrameRef, Mesh};
use fid_scan_mesh::defects::{detect_defects, DefectOptions, DefectReport};
use fid_scan_mesh::repair::{fix_topology, Repaired, TopoStats};
use fid_scan_mesh::{
    MeshOp, MeshOpBuilder, MeshOpError, MeshOpOutput, MeshView, OpParams, ParamsWriter, Registered, VerifiedMeshView,
    DEFAULT_DEGENERATE_AREA,
};
use fid_types::Determinism;
use std::collections::BTreeSet;

const F: FrameRef = FrameRef::from_bytes([1; 16]);

#[derive(Default)]
struct Plant {
    points: Vec<[f64; 3]>,
    triangles: Vec<[u64; 3]>,
    pairs: Vec<Vec<u64>>,
    edges: Vec<Vec<u64>>,
    vertices: Vec<Vec<u64>>,
    duplicates: Vec<Vec<u64>>,
    degenerates: Vec<Vec<u64>>,
    winding: Vec<Vec<u64>>,
    slot: usize,
}
impl Plant {
    /// Adds a part 10 apart from the last one; returns its first vertex and triangle.
    fn part(&mut self, points: &[[f64; 3]], triangles: &[[u64; 3]]) -> (u64, u64) {
        let (v, t) = (self.points.len() as u64, self.triangles.len() as u64);
        let x = 10. * self.slot as f64;
        self.slot += 1;
        self.points.extend(points.iter().map(|p| [p[0] + x, p[1], p[2]]));
        self.triangles.extend(triangles.iter().map(|t| t.map(|i| i + v)));
        (v, t)
    }
    fn mesh(&self) -> Mesh {
        Mesh::from_points(F, &self.points, &self.triangles).unwrap()
    }
}

/// 7 intersecting pairs, 3 non-manifold edges, 2 non-manifold vertices, 4 duplicates, 5 degenerates
/// and 6 flipped triangles, the intersections only if asked for.
fn planted(intersections: bool) -> Plant {
    let mut p = Plant::default();
    for k in 0..if intersections { 7 } else { 0 } {
        let dy = 0.1 * f64::from(k);
        let points = [[0., 0., 0.], [4., 0., 0.], [0., 4., 0.], [1., 0.5 + dy, -1.], [1., 0.6 + dy, 2.], [1.5, 1., 2.]];
        let (_, t) = p.part(&points, &[[0, 1, 2], [3, 4, 5]]);
        p.pairs.push(vec![t, t + 1]);
    }
    for _ in 0..3 {
        // The first two are nearly flat, the third stands up.
        let points = [[0., 0., 0.], [0., 1., 0.], [1., 0.5, 0.], [-1., 0.5, 0.1], [0., 0.5, 1.]];
        let (v, _) = p.part(&points, &[[0, 4, 1], [0, 2, 1], [1, 3, 0]]);
        p.edges.push(vec![v, v + 1]);
    }
    for _ in 0..2 {
        let points = [[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [-1., 0., 0.], [-1., -1., 0.]];
        let (v, _) = p.part(&points, &[[0, 1, 2], [0, 3, 4]]);
        p.vertices.push(vec![v]);
    }
    for _ in 0..4 {
        let (_, t) = p.part(&[[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]], &[[0, 1, 2], [2, 1, 0]]);
        p.duplicates.push(vec![t + 1, t]);
    }
    for k in 0..5 {
        // Two repeat a vertex, three are collinear with coordinates that are not exact decimals.
        let t = if k < 2 { [0, 1, 1] } else { [0, 1, 2] };
        let (_, t) = p.part(&[[0.; 3], [0.25, 0.25, 0.25], [0.75, 0.75, 0.75]], &[t]);
        p.degenerates.push(vec![t]);
    }
    // A 12 x 6 sheet in which every fourth cell of a row has its first triangle flipped.
    let n = 12u64;
    let points: Vec<[f64; 3]> =
        (0..7 * (n + 1)).map(|k| [0.5 * (k % (n + 1)) as f64, (k / (n + 1)) as f64, 0.]).collect();
    let mut triangles = Vec::new();
    let mut flipped = Vec::new();
    for j in 0..6 {
        for i in 0..n {
            let a = j * (n + 1) + i;
            let q = [a, a + 1, a + n + 2, a + n + 1];
            if (j == 1 || j == 4) && i % 4 == 1 {
                flipped.push([q[0], q[1], q[2]]);
                triangles.extend([[q[0], q[2], q[1]], [q[0], q[2], q[3]]]);
            } else {
                triangles.extend([[q[0], q[1], q[2]], [q[0], q[2], q[3]]]);
            }
        }
    }
    let (v, _) = p.part(&points, &triangles);
    assert_eq!(flipped.len(), 6);
    for [a, b, c] in flipped {
        for (a, b) in [(a, b), (b, c), (c, a)] {
            p.winding.push(vec![v + a.min(b), v + a.max(b)]);
        }
    }
    p.winding.sort_unstable();
    p
}
fn ids(r: &DefectReport) -> [Vec<Vec<u64>>; 6] {
    r.kinds().map(|(_, f)| {
        assert_eq!(f.count as usize, f.locations.len());
        f.locations.iter().map(|l| l.ids.clone()).collect()
    })
}

#[test]
fn every_planted_defect_is_found_where_it_is() {
    let p = planted(true);
    let mesh = p.mesh();
    let report = detect_defects(&mesh, &DefectOptions::default()).unwrap();
    let want = [&p.pairs, &p.edges, &p.vertices, &p.duplicates, &p.degenerates, &p.winding].map(Clone::clone);
    assert_eq!(ids(&report), want);
    assert_eq!(report.kinds().map(|k| k.1.count), [7, 3, 2, 4, 5, 18]);
    // The point of a winding defect is the middle of its edge.
    let edge = &report.winding.locations[0];
    let (a, b) = (p.points[edge.ids[0] as usize], p.points[edge.ids[1] as usize]);
    assert_eq!(edge.point, std::array::from_fn(|k| (a[k] + b[k]) * 0.5));
    let many = detect_defects(&mesh, &DefectOptions { threads: 16, ..Default::default() }).unwrap();
    assert_eq!(many, report);
    let capped = detect_defects(&mesh, &DefectOptions { max_locations: 2, ..Default::default() }).unwrap();
    for ((_, c), (_, r)) in capped.kinds().iter().zip(report.kinds()) {
        assert_eq!((c.count, c.locations.as_slice()), (r.count, &r.locations[..2]));
    }
    let q = fid_scan_mesh::mesh_quality(&mesh, DEFAULT_DEGENERATE_AREA).unwrap();
    assert_eq!((q.nonmanifold_edges, q.nonmanifold_vertices, q.degenerate), (3, 2, 5));
    let bad = DefectOptions { degenerate_area: 0., ..Default::default() };
    assert_eq!(detect_defects(&mesh, &bad).unwrap_err().code(), "scan.mesh.invalid_parameter");
}

// ------------------------------------------------------------------ the integer oracle

type I = [i128; 3];
fn minus(a: I, b: I) -> I {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: I, b: I) -> I {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
/// Separating axes in exact integers: two closed triangles are disjoint exactly when one of these
/// axes separates them.
fn meet(s: [I; 3], t: [I; 3]) -> bool {
    let sides = |t: [I; 3]| [minus(t[1], t[0]), minus(t[2], t[1]), minus(t[0], t[2])];
    let (es, et) = (sides(s), sides(t));
    let (n, m) = (cross(es[0], es[1]), cross(et[0], et[1]));
    let mut axes = vec![n, m];
    axes.extend(es.iter().flat_map(|a| et.iter().map(|b| cross(*a, *b))));
    axes.extend(es.iter().chain(&et).map(|e| cross(n, *e)));
    axes.into_iter().all(|x| {
        let along = |t: [I; 3]| t.map(|p| p[0] * x[0] + p[1] * x[1] + p[2] * x[2]);
        let (a, b) = (along(s), along(t));
        a.iter().max() >= b.iter().min() && b.iter().max() >= a.iter().min()
    })
}

/// Triangles whose corners are a few units in the last place apart: 1 + k 2^-52. A pair often misses by
/// one unit, or touches in a corner, an edge or a plane.
#[test]
fn pairs_within_one_unit_in_the_last_place_match_the_integer_oracle() {
    let mut state = 11u64;
    let mut random = |n: u64| {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (state >> 33) % n
    };
    let (mut hits, mut near) = (0, 0);
    for range in [6, 12, 40] {
        let mut used = BTreeSet::new();
        let mut corners: Vec<I> = Vec::new();
        while corners.len() < 240 {
            let t: [I; 3] = std::array::from_fn(|_| std::array::from_fn(|_| i128::from(random(range))));
            let flat = cross(minus(t[1], t[0]), minus(t[2], t[0])) == [0; 3];
            if flat || t.iter().any(|p| used.contains(p)) {
                if used.len() as u64 + 9 >= range.pow(3) {
                    break;
                }
                continue;
            }
            used.extend(t);
            corners.extend(t);
        }
        let points: Vec<[f64; 3]> = corners.iter().map(|p| p.map(|k| 1. + k as f64 * f64::EPSILON)).collect();
        let n = corners.len() as u64 / 3;
        assert!(n > 40, "{n}");
        let triangles: Vec<[u64; 3]> = (0..n).map(|i| [3 * i, 3 * i + 1, 3 * i + 2]).collect();
        let mesh = Mesh::from_points(F, &points, &triangles).unwrap();
        let options =
            DefectOptions { max_locations: usize::MAX, degenerate_area: f64::MIN_POSITIVE, ..Default::default() };
        let found: BTreeSet<Vec<u64>> =
            detect_defects(&mesh, &options).unwrap().self_intersections.locations.into_iter().map(|l| l.ids).collect();
        let at = |i: u64| -> [I; 3] { std::array::from_fn(|k| corners[3 * i as usize + k]) };
        for i in 0..n {
            for j in i + 1..n {
                let want = meet(at(i), at(j));
                assert_eq!(found.contains(&vec![i, j]), want, "{:?} {:?}", at(i), at(j));
                hits += usize::from(want);
                near += usize::from(!want);
            }
        }
    }
    assert!(hits > 500 && near > 500, "{hits} {near}");
}

/// Pairs with one or two common corners, by hand; every order of the corners gives the same answer.
#[test]
fn neighbours_intersect_only_beyond_what_they_share() {
    let base = [[0., 0., 0.], [4., 0., 0.], [0., 4., 0.]];
    for (other, want) in [
        ([[0., 0., 0.], [-4., 0., 0.], [0., -4., 1.]], false),
        ([[0., 0., 0.], [2., 2., 1.], [2., 2., -1.]], true), // runs through the inside from the corner
        ([[0., 0., 0.], [1., 1., 0.], [1., 1., 2.]], true),  // stands on it along a line
        ([[0., 0., 0.], [4., 1., 1.], [1., 4., 1.]], false), // above, touching at the corner
        ([[0., 0., 0.], [1., 2., 0.], [2., 1., 0.]], true),  // inside, in the plane
        ([[0., 0., 0.], [-1., 2., 0.], [-2., 1., 0.]], false), // beside, in the plane
        ([[0., 0., 0.], [4., 0., 0.], [0., -4., 0.]], false), // flat neighbours
        ([[0., 0., 0.], [4., 0., 0.], [0., 0., 4.]], false), // a right angle
        ([[0., 0., 0.], [4., 0., 0.], [1., 1., 0.]], true),  // folded back flat
        ([[0., 0., 0.], [4., 0., 0.], [1., 1., 1e-300]], false), // folded, not quite flat
    ] {
        for turn in 0..3 {
            for swap in [false, true] {
                let mut t = [other[turn], other[(turn + 1) % 3], other[(turn + 2) % 3]];
                if swap {
                    t.swap(0, 1);
                }
                // As a soup: common corners have equal coordinates but their own numbers.
                let points = [base[0], base[1], base[2], t[0], t[1], t[2]];
                let mesh = Mesh::from_points(F, &points, &[[0, 1, 2], [3, 4, 5]]).unwrap();
                let r = detect_defects(&mesh, &DefectOptions::default()).unwrap();
                assert_eq!(r.self_intersections.count, u64::from(want), "{t:?}");
            }
        }
    }
}

// ------------------------------------------------------------------ repair

struct NoParams;
impl OpParams for NoParams {
    fn write(&self, _: &mut ParamsWriter) -> Result<(), MeshOpError> {
        Ok(())
    }
}
/// Writes a repair as a mesh operation.
struct Fix(Repaired);
impl MeshOp for Fix {
    const ID: &'static str = "mesh.test_repair@1";
    const DETERMINISM: Determinism = Determinism::D0;
    type Params = NoParams;
    fn run(
        &self,
        i: &[VerifiedMeshView<'_>],
        _: &NoParams,
        out: &mut MeshOpBuilder<'_, '_>,
    ) -> Result<(), MeshOpError> {
        self.0.write(i, out)
    }
}
fn repair(view: MeshView<'_>) -> (MeshOpOutput, TopoStats) {
    let input = view.verified(&view.digest()).unwrap();
    let fixed = fix_topology(&input, DEFAULT_DEGENERATE_AREA).unwrap();
    let stats = fixed.stats.clone();
    (Registered::new(Fix(fixed)).unwrap().run(&[input], &NoParams).unwrap(), stats)
}

#[test]
fn the_passes_leave_no_topological_defect() {
    let p = planted(false);
    let mesh = p.mesh();
    let (out, stats) = repair(MeshView::unflagged(&mesh));
    assert!(detect_defects(out.mesh(), &DefectOptions::default()).unwrap().is_clean());
    let counts = (stats.duplicates_removed, stats.degenerates_removed, stats.fins_removed, stats.vertices_split);
    assert_eq!((counts, stats.flipped), ((4, 5, 3, 2), 6));
    assert!(stats.non_orientable.is_empty());
    assert_eq!(out.mesh().triangle_count(), mesh.triangle_count() - 12);
    // Of each fin the two flat triangles stay: nothing is left as high as the upright one.
    assert!((0..out.mesh().vertex_count()).all(|i| out.mesh().vertex(i).unwrap()[2] < 0.5));
}

#[test]
fn a_bow_tie_becomes_two_fans() {
    let points = [[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [-1., 0., 0.], [-1., -1., 0.]];
    let mesh = Mesh::from_points(F, &points, &[[0, 1, 2], [0, 3, 4]]).unwrap();
    let (out, stats) = repair(MeshView::unflagged(&mesh));
    assert_eq!(stats.vertices_split, 1);
    assert_eq!(out.mesh().vertex_count(), 6);
    assert_eq!(out.mesh().vertex(0), out.mesh().vertex(5));
    assert_eq!(out.mesh().triangles().collect::<Vec<_>>(), [[0, 1, 2], [5, 3, 4]]);
}

/// A band of `n` quadrilaterals closed with a half twist.
fn mobius(n: u64) -> Mesh {
    let mut points = Vec::new();
    for i in 0..n {
        let a = std::f64::consts::TAU * i as f64 / n as f64;
        for s in [-0.3, 0.3] {
            let r = 1. + s * (a / 2.).cos();
            points.push([r * a.cos(), r * a.sin(), s * (a / 2.).sin()]);
        }
    }
    let mut t = Vec::new();
    for i in 0..n {
        let (a, b) = (2 * i, 2 * i + 1);
        let (c, d) = if i + 1 < n { (a + 2, b + 2) } else { (1, 0) };
        t.extend([[a, b, c], [b, d, c]]);
    }
    Mesh::from_points(F, &points, &t).unwrap()
}

#[test]
fn a_mobius_band_keeps_one_seam() {
    let mesh = mobius(12);
    let (out, stats) = repair(MeshView::unflagged(&mesh));
    assert_eq!(stats.non_orientable.len(), 1);
    let seam = &stats.non_orientable[0];
    assert_eq!((seam.component, seam.edges.len()), (0, 1));
    let left = detect_defects(out.mesh(), &DefectOptions::default()).unwrap();
    assert_eq!(left.winding.count, 1);
    assert_eq!(left.winding.locations[0].ids, seam.edges[0]);
    assert_eq!(left.winding.locations[0].point, seam.location);
}

/// A closed cube with one turned face triangle, which a hole fill made, and all others inside out.
#[test]
fn the_smaller_part_is_turned_and_flags_follow() {
    struct Make;
    impl MeshOp for Make {
        const ID: &'static str = "mesh.test_make@1";
        const DETERMINISM: Determinism = Determinism::D0;
        type Params = NoParams;
        fn run(
            &self,
            _: &[VerifiedMeshView<'_>],
            _: &NoParams,
            out: &mut MeshOpBuilder<'_, '_>,
        ) -> Result<(), MeshOpError> {
            for i in 0..8u32 {
                out.add_vertex([f64::from(i & 1), f64::from(i >> 1 & 1), f64::from(i >> 2 & 1)])?;
            }
            let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
            for (k, q) in quads.iter().enumerate() {
                for (j, t) in [[q[0], q[1], q[2]], [q[0], q[2], q[3]]].into_iter().enumerate() {
                    if (k, j) == (2, 1) {
                        out.create_triangle(t)?;
                    } else {
                        out.derive_triangle(&[fid_scan_mesh::TriRef::new(0, 0)], [t[0], t[2], t[1]])?;
                    }
                }
            }
            Ok(())
        }
    }
    let seed = Mesh::from_points(F, &[[0.; 3], [1., 0., 0.], [0., 1., 0.]], &[[0, 1, 2]]).unwrap();
    let view = MeshView::unflagged(&seed);
    let made = Registered::new(Make).unwrap().run(&[view.verified(&view.digest()).unwrap()], &NoParams).unwrap();
    let (out, stats) = repair(MeshView::of_output(&made).unwrap());
    // The one that disagrees with the other eleven, although that leaves the box inside out.
    assert_eq!((stats.flipped, stats.inward), (1, 1));
    let flags: Vec<bool> = (0..12).map(|t| out.synthesized().get(t).unwrap()).collect();
    assert_eq!(flags, (0..12).map(|t| t == 5).collect::<Vec<_>>());
    let volume: f64 = out
        .mesh()
        .triangles()
        .map(|t| {
            let [a, b, c] = t.map(|i| out.mesh().vertex(i).unwrap());
            a[0] * (b[1] * c[2] - b[2] * c[1]) + a[1] * (b[2] * c[0] - b[0] * c[2]) + a[2] * (b[0] * c[1] - b[1] * c[0])
        })
        .sum();
    assert_eq!(volume, -6.);
    // Turn the synthesized one alone and it comes back turned and still synthesized.
    let (again, stats) = repair(MeshView::of_output(&out).unwrap());
    assert_eq!((stats, again.output_digest()), (TopoStats { inward: 1, ..Default::default() }, out.output_digest()));
}
