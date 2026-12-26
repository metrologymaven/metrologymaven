//! Performance-optimization safety net for `fid-geo-dist` (Target #16):
//! - `closest_on_triangle` exact Voronoi region coverage (interior, all 3 edges, all 3 vertices,
//!   and degenerate zero-area triangles)
//! - `MeshTarget::closest` vs `MeshTarget::closest_brute` exact bit-level distance & feature parity
//!   across 200 queries on a curved multi-patch mesh (guards stack DFS & precomputed triangle frames!)
//! - `project_batch` 1-thread vs 4-thread byte-exact `encode()` parity, `max_distance` cutoff,
//!   `TriangleSubset` filtering, directional projection, and `summary()` exact statistics.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use core::sync::atomic::AtomicBool;

use fid_geo_dist::{
    closest_on_triangle, encode, project_batch, summary, BatchConfig, Feature, MeshQuery, MeshTarget,
    ProjectionOptions, SignTarget, TriangleSubset,
};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{FrameRef, Mesh, PointSet};

struct Rng(u64);
impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn signed(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0)) * 2.0 - 1.0
    }
}

fn curved_closed_prism() -> (Mesh, PrimitiveBvh) {
    // 10x10 top + bottom closed wavy block (well-oriented manifold mesh).
    let verts = [
        [-0.04, -0.03, -0.015],
        [0.04, -0.03, -0.015],
        [0.04, 0.03, -0.015],
        [-0.04, 0.03, -0.015],
        [-0.04, -0.03, 0.015],
        [0.04, -0.03, 0.015],
        [0.04, 0.03, 0.015],
        [-0.04, 0.03, 0.015],
        [0.0, 0.0, 0.022], // raised top apex for tilted faces
    ];
    let tris = [
        // bottom (-z)
        [0, 2, 1],
        [0, 3, 2],
        // sides
        [0, 1, 5],
        [0, 5, 4],
        [1, 2, 6],
        [1, 6, 5],
        [2, 3, 7],
        [2, 7, 6],
        [3, 0, 4],
        [3, 4, 7],
        // pyramid top (+z)
        [4, 5, 8],
        [5, 6, 8],
        [6, 7, 8],
        [7, 4, 8],
    ];
    let mesh = Mesh::from_points(FrameRef::from_bytes([2; 16]), &verts, &tris).unwrap();
    let payload: Vec<u64> = (0..tris.len() as u64).collect();
    let bvh = PrimitiveBvh::build(&mesh, &payload, 1).unwrap();
    (mesh, bvh)
}

#[test]
fn closest_on_triangle_all_seven_voronoi_regions_and_degenerate_tri() {
    let a = [0.0, 0.0, 0.0];
    let b = [1.0, 0.0, 0.0];
    let c = [0.0, 1.0, 0.0];

    let cases: [([f64; 3], [f64; 3], Feature); 7] = [
        ([0.25, 0.25, 0.5], [0.25, 0.25, 0.0], Feature::Interior),
        ([-0.3, -0.4, 0.2], a, Feature::Vertex(0)),
        ([1.5, -0.2, -0.1], b, Feature::Vertex(1)),
        ([-0.2, 1.4, 0.3], c, Feature::Vertex(2)),
        ([0.5, -0.3, 0.1], [0.5, 0.0, 0.0], Feature::Edge(0)),
        ([0.7, 0.7, -0.2], [0.5, 0.5, 0.0], Feature::Edge(1)),
        ([-0.4, 0.5, 0.0], [0.0, 0.5, 0.0], Feature::Edge(2)),
    ];
    for (p, expected_foot, expected_feat) in cases {
        let foot = closest_on_triangle(p, a, b, c).unwrap();
        assert_eq!(foot.feature, expected_feat, "wrong Voronoi feature for {p:?}");
        for k in 0..3 {
            assert!((foot.foot[k] - expected_foot[k]).abs() <= 1e-14, "foot drift for {p:?}");
        }
        let exp_d2 = (0..3).map(|k| (p[k] - expected_foot[k]).powi(2)).sum::<f64>();
        assert!((foot.dist2 - exp_d2).abs() <= 1e-14, "dist2 drift for {p:?}: got={}, exp={exp_d2}", foot.dist2);
    }

    // Collinear degenerate triangle must still return valid closest point on segment without panic.
    let deg = closest_on_triangle([0.5, 0.2, 0.0], [0.0, 0.0, 0.0], [0.5, 0.0, 0.0], [1.0, 0.0, 0.0]).unwrap();
    assert!((deg.foot[0] - 0.5).abs() <= 1e-14 && deg.foot[1].abs() <= 1e-14);
    assert!((deg.dist2 - 0.04).abs() <= 1e-14, "degenerate dist2 drift: {}", deg.dist2);
}

#[test]
fn mesh_target_closest_matches_brute_force_and_batch_matches_across_threads() {
    let (mesh, bvh) = curved_closed_prism();
    let mt = MeshTarget::new(&mesh, &bvh).unwrap();
    let st = SignTarget::new(mt).unwrap();
    let mut rng = Rng(0xD157_0042);

    let mut pts = Vec::with_capacity(300);
    for _ in 0..300 {
        pts.push([rng.signed() * 0.08, rng.signed() * 0.06, rng.signed() * 0.05]);
    }

    // 1. Exact parity between BVH-accelerated MeshTarget::closest and brute-force closest_brute!
    let q_all = MeshQuery::default();
    for &p in &pts {
        let fast = st.target().closest(p, &q_all).unwrap();
        let brute = st.target().closest_brute(p, &q_all).unwrap();
        assert_eq!(fast, brute, "BVH MeshTarget::closest diverged from closest_brute on {p:?}");
    }

    // 2. Batch projection: 1 thread vs 4 threads byte-exact encode() parity + independent summary oracle.
    let ps = PointSet::from_points(FrameRef::from_bytes([2; 16]), &pts).unwrap();
    let cancel = AtomicBool::new(false);
    let opts = ProjectionOptions { max_distance: Some(0.05), subset: None, direction: None };
    let b1 = project_batch(&ps, &st, &opts, &BatchConfig { threads: 1, block: 64 }, &cancel).unwrap();
    let b4 = project_batch(&ps, &st, &opts, &BatchConfig { threads: 4, block: 64 }, &cancel).unwrap();
    assert_eq!(encode(&b1), encode(&b4), "1-thread vs 4-thread batch projection bytes diverged");
    let sum = summary(&b1).unwrap();
    assert!(sum.hits > 200 && sum.no_hits > 0 && sum.hits + sum.no_hits == pts.len() as u64);
    let signed_hits: Vec<f64> = b1
        .iter()
        .filter_map(|p| match p {
            fid_geo_dist::Projection::Hit(h) => h.sign_defined().then_some(h.signed_distance),
            _ => None,
        })
        .collect();
    assert!(!signed_hits.is_empty());
    let exp_min = signed_hits.iter().copied().fold(f64::INFINITY, f64::min);
    let exp_max = signed_hits.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let exp_mean = signed_hits.iter().sum::<f64>() / signed_hits.len() as f64;
    assert!((sum.min_signed.unwrap() - exp_min).abs() <= 1e-14);
    assert!((sum.max_signed.unwrap() - exp_max).abs() <= 1e-14);
    assert!((sum.mean_signed.unwrap() - exp_mean).abs() <= 1e-14);

    // 3. TriangleSubset restriction (top pyramid triangles 10..14 only) — non-vacuous hit count check!
    let sub = TriangleSubset::new(&[10, 11, 12, 13], mesh.triangle_count()).unwrap();
    let opts_sub = ProjectionOptions { max_distance: None, subset: Some(&sub), direction: None };
    let b_sub = project_batch(&ps, &st, &opts_sub, &BatchConfig { threads: 1, block: 64 }, &cancel).unwrap();
    let mut sub_hits = 0usize;
    for pr in &b_sub {
        if let fid_geo_dist::Projection::Hit(h) = pr {
            assert!((10..14).contains(&h.entity_id), "subset hit outside 10..14: {}", h.entity_id);
            sub_hits += 1;
        }
    }
    assert_eq!(sub_hits, pts.len(), "unbounded TriangleSubset must produce hits for all points");

    // 4. Directional projection along -Z hits top pyramid from above with exact analytical Z!
    // Pyramid base [-0.04, 0.04] x [-0.03, 0.03] at z = 0.015, apex (0, 0, 0.022) ->
    // z_surface(x, y) = 0.022 - 0.007 * max(|x|/0.04, |y|/0.03).
    let above: Vec<[f64; 3]> =
        (0..25).map(|i| [(i % 5) as f64 * 0.01 - 0.02, (i / 5) as f64 * 0.01 - 0.02, 0.05]).collect();
    let ps_above = PointSet::from_points(FrameRef::from_bytes([2; 16]), &above).unwrap();
    let opts_dir = ProjectionOptions { max_distance: Some(0.1), subset: None, direction: Some([0.0, 0.0, -1.0]) };
    let d1 = project_batch(&ps_above, &st, &opts_dir, &BatchConfig { threads: 1, block: 64 }, &cancel).unwrap();
    let d4 = project_batch(&ps_above, &st, &opts_dir, &BatchConfig { threads: 4, block: 64 }, &cancel).unwrap();
    assert_eq!(encode(&d1), encode(&d4));
    for (&q, pr) in above.iter().zip(&d1) {
        let fid_geo_dist::Projection::Hit(h) = pr else { panic!("expected directional hit for {q:?}") };
        let z_exp = 0.022 - 0.007 * (q[0].abs() / 0.04).max(q[1].abs() / 0.03);
        assert!((h.foot[0] - q[0]).abs() <= 1e-14 && (h.foot[1] - q[1]).abs() <= 1e-14);
        assert!((h.foot[2] - z_exp).abs() <= 1e-14, "directional z mismatch: {} vs {z_exp}", h.foot[2]);
        assert!((h.distance - (0.05 - z_exp)).abs() <= 1e-14, "directional distance mismatch");
    }
}

fn wavy_grid_mesh(nx: usize, ny: usize) -> (Mesh, PrimitiveBvh) {
    let mut verts = Vec::with_capacity((nx + 1) * (ny + 1));
    let mut tris = Vec::with_capacity(nx * ny * 2 + 2);
    for j in 0..=ny {
        for i in 0..=nx {
            let x = (i as f64 / nx as f64) * 0.1 - 0.05;
            let y = (j as f64 / ny as f64) * 0.1 - 0.05;
            let z = 0.008 * (x * 40.0).sin() * (y * 35.0).cos() + 0.02 * x;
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
    // Append one needle/sliver and one collinear degenerate triangle to exercise fallback paths.
    let base = verts.len() as u64;
    verts.push([0.06, 0.0, 0.0]);
    verts.push([0.08, 0.0, 0.0]);
    verts.push([0.07, 1e-9, 0.0]);
    verts.push([0.09, 0.0, 0.0]);
    tris.push([base, base + 1, base + 2]);
    tris.push([base, base + 1, base + 3]);

    let mesh = Mesh::from_points(FrameRef::from_bytes([9; 16]), &verts, &tris).unwrap();
    let payload: Vec<u64> = (0..tris.len() as u64).collect();
    let bvh = PrimitiveBvh::build(&mesh, &payload, 1).unwrap();
    (mesh, bvh)
}

fn assert_proj_bit_exact(got: &fid_geo_dist::MeshProjection, exp: &fid_geo_dist::MeshProjection, ctx: &str) {
    match (got, exp) {
        (fid_geo_dist::MeshProjection::NoHit, fid_geo_dist::MeshProjection::NoHit) => {}
        (fid_geo_dist::MeshProjection::Hit(a), fid_geo_dist::MeshProjection::Hit(b)) => {
            assert_eq!(a.tri, b.tri, "{ctx}: tri mismatch");
            assert_eq!(a.feature, b.feature, "{ctx}: feature mismatch");
            assert_eq!(a.dist2.to_bits(), b.dist2.to_bits(), "{ctx}: dist2 bits mismatch");
            assert_eq!(a.dist.to_bits(), b.dist.to_bits(), "{ctx}: dist bits mismatch");
            for k in 0..3 {
                assert_eq!(a.foot[k].to_bits(), b.foot[k].to_bits(), "{ctx}: foot[{k}] bits mismatch");
            }
        }
        _ => panic!("{ctx}: hit/no-hit mismatch: got={got:?}, exp={exp:?}"),
    }
}

#[test]
fn mesh_accel_small_and_large_match_brute_bit_exact_with_hints_subset_and_batch() {
    use fid_geo_dist::{DistError, MeshAccel, MeshProjection};

    // Test BOTH small mesh (14 tris -> SmallBoxes SoA path) and large wavy mesh (202 tris -> BVH path).
    let (m_small, b_small) = curved_closed_prism();
    let (m_large, b_large) = wavy_grid_mesh(10, 10);

    for (label, mesh, bvh) in [("small_prism", &m_small, &b_small), ("large_wavy", &m_large, &b_large)] {
        let mt = MeshTarget::new(mesh, bvh).unwrap();
        let accel = MeshAccel::new(mt).unwrap();
        let nt = mesh.triangle_count();
        let mut rng = Rng(0xACC3_1000 ^ nt);

        let mut pts = Vec::with_capacity(240);
        // Include near-surface, far, edge/vertex, and near-sliver queries.
        for _ in 0..200 {
            pts.push([rng.signed() * 0.09, rng.signed() * 0.08, rng.signed() * 0.04]);
        }
        for i in 0..20 {
            let t = i as f64 / 20.0;
            pts.push([0.06 + 0.03 * t, (i as f64 - 10.0) * 1e-4, 0.001 * (i as f64 - 10.0)]);
        }
        // Include exact mesh vertices and triangle centroids (exact ties & deep interiors).
        for t in 0..20.min(nt) {
            let [ia, ib, ic] = mesh.triangle(t).unwrap();
            let a = mesh.vertex(ia).unwrap();
            let b = mesh.vertex(ib).unwrap();
            let c = mesh.vertex(ic).unwrap();
            pts.push([(a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0, (a[2] + b[2] + c[2]) / 3.0 + 1e-4]);
        }

        let sub_ids: Vec<u64> = (0..nt).step_by(2).collect();
        let subset = TriangleSubset::new(&sub_ids, nt).unwrap();

        let queries = [
            ("unbounded", MeshQuery::default()),
            ("max_dist", MeshQuery { max_distance: Some(0.015), subset: None }),
            ("subset", MeshQuery { max_distance: None, subset: Some(&subset) }),
            ("subset_max_dist", MeshQuery { max_distance: Some(0.02), subset: Some(&subset) }),
        ];

        for (qname, q) in &queries {
            let mut expected = Vec::with_capacity(pts.len());
            let mut hint_ids = Vec::with_capacity(pts.len());
            let mut hint_valid = Vec::with_capacity(pts.len());

            for (i, &p) in pts.iter().enumerate() {
                let brute = mt.closest_brute(p, q).unwrap();
                let bvh_res = mt.closest(p, q).unwrap();
                let acc_none = accel.closest(p, q).unwrap();
                assert_proj_bit_exact(&bvh_res, &brute, &format!("{label}/{qname}/mt[{i}]"));
                assert_proj_bit_exact(&acc_none, &brute, &format!("{label}/{qname}/accel[{i}]"));

                // Test correct hint, wrong hint, out-of-range hint, and subset-excluded hint.
                let true_tri = match brute {
                    MeshProjection::Hit(h) => h.tri,
                    MeshProjection::NoHit => 0,
                };
                for h in [Some(true_tri), Some((true_tri + 1) % nt), Some(nt + 5), Some(1)] {
                    let acc_h = accel.closest_hint(p, q, h).unwrap();
                    assert_proj_bit_exact(&acc_h, &brute, &format!("{label}/{qname}/hint={h:?}[{i}]"));
                }

                hint_ids.push(if i % 3 == 0 { true_tri } else { (true_tri + 3) % nt });
                hint_valid.push(i % 4 != 3);
                expected.push(brute);
            }

            // Hoisted visit_closest_batch must match bit-for-bit both without and with hints.
            for hints in [None, Some((hint_ids.as_slice(), hint_valid.as_slice()))] {
                let mut seen = 0usize;
                let res = accel.visit_closest_batch(&pts, q, hints, |i, proj| -> Result<(), ()> {
                    assert_eq!(i, seen);
                    assert_proj_bit_exact(&proj, &expected[i], &format!("{label}/{qname}/batch[{i}]"));
                    seen += 1;
                    Ok(())
                });
                assert_eq!(res, Ok(Ok(())));
                assert_eq!(seen, pts.len());
            }
        }

        // Batch validation must report exact offending index upfront before invoking callback.
        let bad_nan = [[0.0, 0.0, 0.0], [0.0, f64::NAN, 0.0], [0.0, 0.0, 0.0]];
        let mut called = 0usize;
        let err_nan = accel.visit_closest_batch(&bad_nan, &MeshQuery::default(), None, |_, _| -> Result<(), ()> {
            called += 1;
            Ok(())
        });
        assert_eq!(err_nan, Err((1, DistError::NonFiniteQuery)));
        assert_eq!(called, 0);

        let bad_range = [[0.0, 0.0, 0.0], [0.0, 0.0, 0.0], [1e100, 0.0, 0.0]];
        let err_range = accel.visit_closest_batch(&bad_range, &MeshQuery::default(), None, |_, _| -> Result<(), ()> {
            called += 1;
            Ok(())
        });
        assert_eq!(err_range, Err((2, DistError::QueryOutOfRange)));
        assert_eq!(called, 0);
    }
}

#[test]
fn mesh_accel_high_offset_near_gate_slivers_match_brute_bit_exact() {
    use fid_geo_dist::MeshAccel;

    // Build tilted slivers right above DEGENERACY_GATE = 2^-40 (sin(angle) ~ 1.2 * 2^-20)
    // at a large coordinate offset (1000 m) alongside well-shaped partner triangles.
    // Exercises TriPlanes slab [plane_lo, plane_hi] soundness on adversarial slivers.
    let off = [1000.0, -750.0, 500.0];
    let h = 1.25 * 2.0_f64.powi(-20);
    let verts = vec![
        // Sliver 0 (just above DEGENERACY_GATE, tilted across all 3 axes)
        [off[0], off[1], off[2]],
        [off[0] + 1.0, off[1] + 0.7, off[2] - 0.4],
        [off[0] + 0.5, off[1] + 0.35 + h, off[2] - 0.2 + 0.6 * h],
        // Sliver 1 (tiny edge at high offset, also near gate)
        [off[0] + 0.1, off[1] + 0.2, off[2] + 0.3],
        [off[0] + 0.1 + 1e-3, off[1] + 0.2 + 7e-4, off[2] + 0.3 - 4e-4],
        [off[0] + 0.1 + 5e-4, off[1] + 0.2 + 3.5e-4 + 2e-3 * h, off[2] + 0.3 - 2e-4 + 1e-3 * h],
        // Well-shaped nearby partner triangle creating a tight initial bound
        [off[0] + 0.5, off[1] + 0.35, off[2] - 0.2 + 1e-6],
        [off[0] + 0.6, off[1] + 0.35, off[2] - 0.2 + 1e-6],
        [off[0] + 0.5, off[1] + 0.45, off[2] - 0.2 + 1e-6],
    ];
    let tris = vec![[0, 1, 2], [3, 4, 5], [6, 7, 8]];
    let mesh = Mesh::from_points(FrameRef::from_bytes([11; 16]), &verts, &tris).unwrap();
    let payload: Vec<u64> = (0..tris.len() as u64).collect();
    let bvh = PrimitiveBvh::build(&mesh, &payload, 1).unwrap();
    let mt = MeshTarget::new(&mesh, &bvh).unwrap();
    let accel = MeshAccel::new(mt).unwrap();

    let mut pts = Vec::new();
    // Exact points on the slivers (barycentric combinations) and tiny normal offsets.
    for tri in &tris {
        let a = verts[tri[0] as usize];
        let b = verts[tri[1] as usize];
        let c = verts[tri[2] as usize];
        for (wa, wb, wc) in [
            (1.0, 0.0, 0.0),
            (0.0, 1.0, 0.0),
            (0.0, 0.0, 1.0),
            (0.5, 0.5, 0.0),
            (0.33, 0.33, 0.34),
            (0.01, 0.98, 0.01),
            (0.98, 0.01, 0.01),
        ] {
            let q = [
                wa * a[0] + wb * b[0] + wc * c[0],
                wa * a[1] + wb * b[1] + wc * c[1],
                wa * a[2] + wb * b[2] + wc * c[2],
            ];
            pts.push(q);
            pts.push([q[0], q[1], q[2] + 1e-9]);
            pts.push([q[0], q[1] - 1e-8, q[2] - 1e-8]);
        }
    }
    let q_all = MeshQuery::default();
    for (i, &p) in pts.iter().enumerate() {
        let brute = mt.closest_brute(p, &q_all).unwrap();
        let acc = accel.closest(p, &q_all).unwrap();
        assert_proj_bit_exact(&acc, &brute, &format!("sliver_offset[{i}]"));
        // Also test with partner triangle 2 as hint (tight initial bound before testing slivers 0 & 1).
        let acc_h = accel.closest_hint(p, &q_all, Some(2)).unwrap();
        assert_proj_bit_exact(&acc_h, &brute, &format!("sliver_offset_hint2[{i}]"));
    }
}
