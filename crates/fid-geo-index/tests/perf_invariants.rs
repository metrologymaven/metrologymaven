//! Performance-optimization safety net for `fid-geo-index`:
//! brute-force oracle parity for high-hit-count BVH queries (directly stressing `collect()`),
//! clustered/duplicate/collinear/coplanar KD-tree `knn(k=1, 8, 32)`, `radius`, `in_box`,
//! `ordered_visit`, `nearest_box`, and D0 byte-exact serialization invariance.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::ops::ControlFlow;

use fid_geo_index::{dist2, Neighbour, PointIndex, PointTree, PrimitiveBvh};
use fid_geo_types::{Aabb, FrameRef, Mesh, PointBuffer};

struct Rng(u64);
impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0)
    }
    fn signed(&mut self) -> f64 {
        self.unit() * 2.0 - 1.0
    }
}

fn build_wave_grid_mesh(nx: usize, ny: usize) -> Mesh {
    let mut verts = Vec::with_capacity((nx + 1) * (ny + 1));
    let mut tris = Vec::with_capacity(nx * ny * 2);
    for j in 0..=ny {
        for i in 0..=nx {
            let x = i as f64 * 0.01;
            let y = j as f64 * 0.01;
            let z = 0.005 * ((x * 20.0).sin() * (y * 20.0).cos());
            verts.push([x, y, z]);
        }
    }
    for j in 0..ny {
        for i in 0..nx {
            let a = (j * (nx + 1) + i) as u64;
            let b = a + 1;
            let c = a + (nx + 1) as u64;
            let d = c + 1;
            tris.push([a, b, d]);
            tris.push([a, d, c]);
        }
    }
    Mesh::from_points(FrameRef::from_bytes([7; 16]), &verts, &tris).unwrap()
}

fn brute_box_dist2(aabb: Aabb, p: [f64; 3]) -> f64 {
    let lo = aabb.min();
    let hi = aabb.max();
    let mut sum = 0.0;
    for k in 0..3 {
        let d = if p[k] < lo[k] {
            lo[k] - p[k]
        } else if p[k] > hi[k] {
            p[k] - hi[k]
        } else {
            0.0
        };
        sum += d * d;
    }
    sum
}

#[test]
fn bvh_high_hit_count_queries_match_brute_force_and_are_d0_exact() {
    // 46x45 grid -> 4,140 triangles: stresses collect() on full-mesh box/sphere hits.
    let mesh = build_wave_grid_mesh(46, 45);
    let n_tri = mesh.triangle_count() as usize;
    let payload: Vec<u64> = (0..n_tri as u64).map(|i| i * 3 + 11).collect();
    let bvh1 = PrimitiveBvh::build(&mesh, &payload, 1).unwrap();
    let bvh2 = PrimitiveBvh::build(&mesh, &payload, 1).unwrap();
    assert_eq!(bvh1.to_bytes(), bvh2.to_bytes(), "BVH serialization must be D0 deterministic");

    // 1. Full-mesh AABB query must return every single triangle exactly once in sorted order.
    let full = bvh1.aabb(&bvh1.bounds().unwrap()).unwrap();
    assert_eq!(full.len(), n_tri);
    for (i, &t) in full.iter().enumerate() {
        assert_eq!(t, i as u64);
    }

    // 2. Partial box & sphere queries compared against brute-force triangle AABBs.
    let mut rng = Rng(0xB0F0_1234);
    for _ in 0..40 {
        let cx = rng.unit() * 0.46;
        let cy = rng.unit() * 0.45;
        let cz = rng.signed() * 0.01;
        let half = 0.03 + rng.unit() * 0.15;
        let lo = [cx - half, cy - half, cz - half];
        let hi = [cx + half, cy + half, cz + half];
        let got_box = bvh1.box_query(lo, hi).unwrap();
        let expected_box: Vec<u64> = (0..n_tri as u64)
            .filter(|&i| {
                let b = bvh1.triangle_aabb(i).unwrap();
                let (bmin, bmax) = (b.min(), b.max());
                (0..3).all(|k| bmax[k] >= lo[k] && bmin[k] <= hi[k])
            })
            .collect();
        assert_eq!(got_box, expected_box, "box_query mismatch");

        let r = 0.02 + rng.unit() * 0.18;
        let got_sph = bvh1.sphere([cx, cy, cz], r).unwrap();
        let expected_sph: Vec<u64> = (0..n_tri as u64)
            .filter(|&i| brute_box_dist2(bvh1.triangle_aabb(i).unwrap(), [cx, cy, cz]) <= r * r)
            .collect();
        assert_eq!(got_sph, expected_sph, "sphere query mismatch");
    }

    // 3. nearest_box and ordered_visit monotonicity & optimality across 50 random points.
    for _ in 0..50 {
        let q = [rng.unit() * 0.6 - 0.07, rng.unit() * 0.6 - 0.07, rng.signed() * 0.08];
        let nb = bvh1.nearest_box(q).unwrap();
        let mut best_d2 = f64::INFINITY;
        for i in 0..n_tri as u64 {
            let d2 = brute_box_dist2(bvh1.triangle_aabb(i).unwrap(), q);
            if d2 < best_d2 {
                best_d2 = d2;
            }
        }
        assert!(
            (nb.distance_sq - best_d2).abs() <= 1e-15,
            "nearest_box distance_sq={} vs brute={best_d2}",
            nb.distance_sq
        );

        let mut prev_lb = 0.0;
        let mut visited_count = 0usize;
        bvh1.ordered_visit(q, |leaf| {
            assert!(leaf.lower_bound_sq() + 1e-15 >= prev_lb, "ordered_visit not non-decreasing");
            prev_lb = leaf.lower_bound_sq();
            visited_count += leaf.triangles().count();
            if visited_count >= 128 {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })
        .unwrap();
        assert!(visited_count >= 128);
    }
}

fn brute_ray_hits_aabb(aabb: Aabb, orig: [f64; 3], dir: [f64; 3], t_min: f64, t_max: f64) -> bool {
    let lo = aabb.min();
    let hi = aabb.max();
    let mut a = t_min;
    let mut z = t_max;
    for k in 0..3 {
        if dir[k] == 0.0 {
            if orig[k] < lo[k] || orig[k] > hi[k] {
                return false;
            }
        } else {
            let t0 = (lo[k] - orig[k]) / dir[k];
            let t1 = (hi[k] - orig[k]) / dir[k];
            let (near, far) = if t0 <= t1 { (t0, t1) } else { (t1, t0) };
            if near > a {
                a = near;
            }
            if far < z {
                z = far;
            }
        }
    }
    a <= z
}

#[test]
fn bvh_axis_aligned_and_diagonal_rays_match_brute_force() {
    let mesh = build_wave_grid_mesh(16, 16);
    let n_tri = mesh.triangle_count() as usize;
    let payload: Vec<u64> = (0..n_tri as u64).collect();
    let bvh = PrimitiveBvh::build(&mesh, &payload, 1).unwrap();

    // Axis-aligned rays (zero components in direction!) + diagonal rays + complete miss ray.
    let rays = [
        ([0.08, 0.08, 0.5], [0.0, 0.0, -1.0], true),
        ([0.08, 0.08, -0.5], [0.0, 0.0, 1.0], true),
        ([-0.1, 0.05, 0.0], [1.0, 0.0, 0.0], true),
        ([0.05, -0.1, 0.0], [0.0, 1.0, 0.0], true),
        ([-0.1, -0.1, 0.1], [1.0, 1.0, -0.5], true),
        ([0.2, 0.2, 0.2], [-1.0, -0.5, -1.0], true),
        ([5.0, 5.0, 5.0], [0.0, 0.0, -1.0], false),
    ];
    for (orig, dir, expect_hit) in rays {
        let got = bvh.ray(orig, dir, 0.0, 10.0).unwrap();
        let expected: Vec<u64> = (0..n_tri as u64)
            .filter(|&i| brute_ray_hits_aabb(bvh.triangle_aabb(i).unwrap(), orig, dir, 0.0, 10.0))
            .collect();
        if expect_hit {
            assert!(!expected.is_empty(), "test ray {orig:?} {dir:?} expected hits");
        } else {
            assert!(expected.is_empty() && got.is_empty(), "off-mesh ray should miss");
        }
        // Conservative BVH rounding margin means every exact hit MUST be returned, and every returned
        // triangle must hit when inflated by tiny roundoff margin (never spurious far-away triangles).
        for &e in &expected {
            assert!(got.binary_search(&e).is_ok(), "BVH ray missed exact triangle {e} for {orig:?} {dir:?}");
        }
        for &g in &got {
            let b = bvh.triangle_aabb(g).unwrap();
            let pad = 1e-11;
            let inflated = Aabb::new(
                [b.min()[0] - pad, b.min()[1] - pad, b.min()[2] - pad],
                [b.max()[0] + pad, b.max()[1] + pad, b.max()[2] + pad],
            )
            .unwrap();
            assert!(
                brute_ray_hits_aabb(inflated, orig, dir, 0.0, 10.0),
                "BVH ray returned non-intersecting triangle {g} for {orig:?} {dir:?}"
            );
        }
        // Strictly sorted ascending IDs & D0 determinism.
        for w in got.windows(2) {
            assert!(w[0] < w[1]);
        }
        assert_eq!(got, bvh.ray(orig, dir, 0.0, 10.0).unwrap());
    }
}

fn brute_knn(pts: &[[f64; 3]], q: [f64; 3], k: usize) -> Vec<Neighbour> {
    let mut all: Vec<Neighbour> =
        pts.iter().enumerate().map(|(i, &p)| Neighbour { index: i as u64, dist2: dist2(p, q) }).collect();
    all.sort_by(|a, b| a.dist2.total_cmp(&b.dist2).then_with(|| a.index.cmp(&b.index)));
    all.truncate(k);
    all
}

#[test]
fn kdtree_k1_and_general_knn_radius_box_match_brute_force_on_adversarial_clouds() {
    let mut rng = Rng(0x4D7E_55AA);
    let mut pts = Vec::with_capacity(2048);
    // 1. Clustered + exact duplicate points (tests tie-breaking on identical dist2).
    for c in 0..8 {
        let base = [(c & 1) as f64 * 0.2, ((c >> 1) & 1) as f64 * 0.2, ((c >> 2) & 1) as f64 * 0.2];
        for _ in 0..120 {
            pts.push([base[0] + rng.signed() * 0.01, base[1] + rng.signed() * 0.01, base[2] + rng.signed() * 0.01]);
        }
        // Exact duplicates at cluster center.
        for _ in 0..8 {
            pts.push(base);
        }
    }
    // 2. Strictly collinear segment.
    for i in 0..256 {
        pts.push([0.5 + i as f64 * 1e-4, 0.5, 0.5]);
    }
    // 3. Strictly coplanar Z=0 sheet.
    for _ in 0..512 {
        pts.push([rng.unit() * 0.3 - 0.15, rng.unit() * 0.3 - 0.15, 0.0]);
    }

    let buf = PointBuffer::from_points(&pts);
    let idx1 = PointIndex::build(&buf, 1).unwrap();
    let idx2 = PointTree::build(&buf, 1).unwrap();
    assert_eq!(idx1.to_bytes(), idx2.to_bytes(), "KD-tree serialization must be D0 deterministic");

    // Mix of on-point queries (exact 0 distance & duplicate ties) and off-point queries.
    let mut queries = Vec::with_capacity(80);
    for i in (0..pts.len()).step_by(pts.len() / 30) {
        queries.push(pts[i]);
    }
    for _ in 0..50 {
        queries.push([rng.unit() * 0.7 - 0.2, rng.unit() * 0.7 - 0.2, rng.unit() * 0.7 - 0.2]);
    }

    for &q in &queries {
        for k in [1usize, 3, 8, 32] {
            let got = idx1.knn(q, k).unwrap();
            let expected = brute_knn(&pts, q, k);
            assert_eq!(got, expected, "knn(k={k}) mismatch for query {q:?}");
        }
        let r = 0.045;
        let got_r = idx1.radius(q, r).unwrap();
        let mut expected_r: Vec<Neighbour> = pts
            .iter()
            .enumerate()
            .filter_map(|(i, &p)| {
                let d2 = dist2(p, q);
                (d2 <= r * r).then_some(Neighbour { index: i as u64, dist2: d2 })
            })
            .collect();
        expected_r.sort_by(|a, b| a.dist2.total_cmp(&b.dist2).then_with(|| a.index.cmp(&b.index)));
        assert_eq!(got_r, expected_r, "radius mismatch for query {q:?}");

        let half = 0.05;
        let bx = Aabb::new([q[0] - half, q[1] - half, q[2] - half], [q[0] + half, q[1] + half, q[2] + half]).unwrap();
        let got_b = idx1.in_box(&bx).unwrap();
        let expected_b: Vec<u64> = pts
            .iter()
            .enumerate()
            .filter_map(|(i, &p)| {
                (p[0] >= q[0] - half
                    && p[0] <= q[0] + half
                    && p[1] >= q[1] - half
                    && p[1] <= q[1] + half
                    && p[2] >= q[2] - half
                    && p[2] <= q[2] + half)
                    .then_some(i as u64)
            })
            .collect();
        assert_eq!(got_b, expected_b, "in_box mismatch for query {q:?}");
    }
}

#[test]
fn bvh_nearest_visit_matches_nearest_box_and_ordered_visit_across_tree_sizes() {
    // Cover single-leaf (<= 8 tris), small multi-node (<= 31 nodes -> 16-slot stack), and
    // large (> 31 nodes -> 64-slot stack) trees.
    for (nx, ny) in [(2usize, 2usize), (4, 4), (24, 24)] {
        let mesh = build_wave_grid_mesh(nx, ny);
        let n_tri = mesh.triangle_count() as usize;
        let payload: Vec<u64> = (0..n_tri as u64).collect();
        let bvh = PrimitiveBvh::build(&mesh, &payload, 1).unwrap();
        let boxes = bvh.triangle_boxes();
        assert_eq!(boxes.len(), n_tri);

        let mut rng = Rng(0x5EED_0000 ^ ((nx as u64) << 8) ^ (ny as u64));
        for _ in 0..30 {
            let q =
                [rng.unit() * (nx as f64 * 0.015) - 0.02, rng.unit() * (ny as f64 * 0.015) - 0.02, rng.signed() * 0.04];
            let nb = bvh.nearest_box(q).unwrap();

            // 1. Unbounded nearest_visit tightening `*bound` must recover bit-exact nearest_box
            //    (distance_sq AND lowest-triangle-index tie break).
            let mut best: Option<(u64, f64)> = None;
            bvh.nearest_visit(q, f64::INFINITY, |tris, bound| {
                for &t_raw in tris {
                    let t = u64::from(t_raw);
                    let d2 = PrimitiveBvh::box_dist2_sq(&q, &boxes[t_raw as usize]);
                    let better = match best {
                        None => true,
                        Some((bt, bd)) => d2 < bd || (d2 == bd && t < bt),
                    };
                    if better {
                        best = Some((t, d2));
                        if d2 < *bound {
                            *bound = d2;
                        }
                    }
                }
                ControlFlow::Continue(())
            })
            .unwrap();
            let (got_t, got_d2) = best.expect("non-empty BVH must find nearest box");
            assert_eq!(got_t, nb.triangle, "nearest_visit tie-break diverged on ({nx},{ny})");
            assert_eq!(got_d2.to_bits(), nb.distance_sq.to_bits(), "nearest_visit d2 diverged");

            // 2. Tight finite bound equal to `nb.distance_sq` must still visit the winning triangle.
            let mut saw_winner = false;
            bvh.nearest_visit(q, nb.distance_sq, |tris, _bound| {
                if tris.iter().any(|&t| u64::from(t) == nb.triangle) {
                    saw_winner = true;
                }
                ControlFlow::Continue(())
            })
            .unwrap();
            assert!(saw_winner, "nearest_visit dropped tie at exact initial_bound_sq");

            // 3. Early ControlFlow::Break stops after the very first leaf.
            let mut leaves = 0usize;
            bvh.nearest_visit(q, f64::INFINITY, |_tris, _bound| {
                leaves += 1;
                ControlFlow::Break(())
            })
            .unwrap();
            assert_eq!(leaves, 1, "nearest_visit must stop immediately on Break");
        }

        // 4. Error handling: NaN / negative initial_bound_sq refused fail-closed.
        assert!(bvh.nearest_visit([0.0, 0.0, 0.0], f64::NAN, |_, _| ControlFlow::Continue(())).is_err());
        assert!(bvh.nearest_visit([0.0, 0.0, 0.0], -1.0, |_, _| ControlFlow::Continue(())).is_err());
        assert!(bvh.nearest_visit([f64::NAN, 0.0, 0.0], f64::INFINITY, |_, _| ControlFlow::Continue(())).is_err());
    }
}

#[test]
fn bvh4_matches_primitive_bvh_bit_for_bit_across_all_queries_and_ray_packets() {
    use fid_geo_index::{Bvh4, Bvh4Node};

    // 64-byte cache-line alignment invariant.
    assert_eq!(core::mem::align_of::<Bvh4Node>(), 64);

    // Single-leaf (<= 8 tris), small multi-node, and large 4,140-triangle mesh.
    for (nx, ny) in [(2usize, 2usize), (6, 6), (46, 45)] {
        let mesh = build_wave_grid_mesh(nx, ny);
        let n_tri = mesh.triangle_count() as usize;
        let payload: Vec<u64> = (0..n_tri as u64).map(|i| i * 5 + 7).collect();
        let bvh = PrimitiveBvh::build(&mesh, &payload, 1).unwrap();
        let bvh4 = Bvh4::from_bvh(&bvh).unwrap();
        assert_eq!(bvh4.triangle_count(), bvh.triangle_count());
        assert_eq!(bvh4.bounds(), bvh.bounds().unwrap());
        assert_eq!(bvh4.payload(0), bvh.payload(0));
        assert_eq!(bvh4.payload(n_tri as u64 - 1), bvh.payload(n_tri as u64 - 1));

        // Full AABB query.
        assert_eq!(bvh4.aabb(&bvh4.bounds()).unwrap(), bvh.aabb(&bvh.bounds().unwrap()).unwrap());

        let mut rng = Rng(0x4444_0000 ^ ((nx as u64) << 8) ^ (ny as u64));
        let scale_x = nx as f64 * 0.01;
        let scale_y = ny as f64 * 0.01;
        for _ in 0..32 {
            let cx = rng.unit() * scale_x;
            let cy = rng.unit() * scale_y;
            let cz = rng.signed() * 0.02;
            let half = 0.01 + rng.unit() * 0.12;
            let lo = [cx - half, cy - half, cz - half];
            let hi = [cx + half, cy + half, cz + half];
            assert_eq!(bvh4.box_query(lo, hi).unwrap(), bvh.box_query(lo, hi).unwrap(), "Bvh4 box_query mismatch");

            let r = 0.01 + rng.unit() * 0.14;
            assert_eq!(bvh4.sphere([cx, cy, cz], r).unwrap(), bvh.sphere([cx, cy, cz], r).unwrap(), "Bvh4 sphere");

            let nb2 = bvh.nearest_box([cx, cy, cz]).unwrap();
            let nb4 = bvh4.nearest_box([cx, cy, cz]).unwrap();
            assert_eq!(nb4.triangle, nb2.triangle, "Bvh4 nearest_box triangle tie-break mismatch");
            assert_eq!(nb4.distance_sq.to_bits(), nb2.distance_sq.to_bits(), "Bvh4 nearest_box d2 mismatch");
        }

        // Coherent & mixed 4-ray packets (including axis-aligned and complete miss rays).
        type RayQuad = [[f64; 3]; 4];
        let packets: [(RayQuad, RayQuad); 3] = [
            ([[0.01, 0.01, 0.5], [0.012, 0.01, 0.5], [0.01, 0.012, 0.5], [0.012, 0.012, 0.5]], [[0.0, 0.0, -1.0]; 4]),
            (
                [[-0.05, -0.05, 0.1], [0.02, 0.02, -0.5], [5.0, 5.0, 5.0], [-0.05, 0.01, 0.0]],
                [[1.0, 1.0, -0.4], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0]],
            ),
            ([[9.0, 9.0, 9.0]; 4], [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 1.0, 1.0]]),
        ];
        for (origins, dirs) in packets {
            let t_min = [0.0; 4];
            let t_max = [10.0; 4];
            let pkt = bvh4.ray_packet_4(origins, dirs, t_min, t_max).unwrap();
            for r in 0..4 {
                let ref_hits = bvh.ray(origins[r], dirs[r], t_min[r], t_max[r]).unwrap();
                let single_hits = bvh4.ray(origins[r], dirs[r], t_min[r], t_max[r]).unwrap();
                assert_eq!(single_hits, ref_hits, "Bvh4 single ray mismatch on lane {r}");
                assert_eq!(pkt[r], ref_hits, "Bvh4 ray_packet_4 mismatch on lane {r}");
            }
        }
    }
}

#[test]
fn kdtree_nearest_zero_alloc_matches_knn_1_bit_for_bit() {
    let mut rng = Rng(0x1111_2222);
    let mut pts = Vec::with_capacity(1024);
    for _ in 0..1000 {
        pts.push([rng.signed(), rng.signed(), rng.signed()]);
    }
    // Exact duplicate ties.
    for _ in 0..24 {
        pts.push([0.25, -0.25, 0.5]);
    }
    let buf = PointBuffer::from_points(&pts);
    let idx = PointIndex::build(&buf, 1).unwrap();
    for _ in 0..100 {
        let q = [rng.signed() * 1.2, rng.signed() * 1.2, rng.signed() * 1.2];
        let a = idx.nearest(q).unwrap();
        let b = idx.knn(q, 1).unwrap();
        assert_eq!(a, b.first().copied());
    }
    assert_eq!(idx.nearest([0.25, -0.25, 0.5]).unwrap(), idx.knn([0.25, -0.25, 0.5], 1).unwrap().first().copied());

    // Empty tree.
    let empty_buf = PointBuffer::from_points(&[]);
    let empty_idx = PointIndex::build(&empty_buf, 1).unwrap();
    assert_eq!(empty_idx.nearest([0.0, 0.0, 0.0]).unwrap(), None);
}
