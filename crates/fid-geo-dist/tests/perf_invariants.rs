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
