//! Performance-optimization safety net for `fid-scan-mesh`:
//! analytical Euler/boundary/non-manifold/angle-quantile parity on closed, open,
//! multi-component, finned, and sliver meshes, vertex-renumbering invariance,
//! and smoothing/hole-filling D0 determinism.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_geo_types::{FrameRef, Mesh};
use fid_scan_mesh::{
    edit::{Action, Params},
    holes::flat::{self, Shape, Which},
    mesh_quality, smooth, MeshView, VerifiedMeshView, DEFAULT_DEGENERATE_AREA,
};

fn build_open_cylinder_mesh(seg_u: usize, seg_v: usize) -> Mesh {
    let mut verts = Vec::with_capacity(seg_u * (seg_v + 1));
    let mut tris = Vec::with_capacity(seg_u * seg_v * 2);
    for j in 0..=seg_v {
        let z = j as f64 * 0.01 + 0.0015 * ((j as f64) * 0.7).sin();
        for i in 0..seg_u {
            let theta =
                (i as f64 / seg_u as f64) * std::f64::consts::TAU + 0.03 * (((i * 3 + j * 5) as f64) * 0.4).sin();
            let rad = 0.05 + 0.004 * ((j as f64) * 0.5 + (i as f64) * 0.25).cos();
            verts.push([rad * theta.cos(), rad * theta.sin(), z]);
        }
    }
    for j in 0..seg_v {
        for i in 0..seg_u {
            let i_next = (i + 1) % seg_u;
            let a = (j * seg_u + i) as u64;
            let b = (j * seg_u + i_next) as u64;
            let c = ((j + 1) * seg_u + i) as u64;
            let d = ((j + 1) * seg_u + i_next) as u64;
            tris.push([a, b, d]);
            tris.push([a, d, c]);
        }
    }
    Mesh::from_points(FrameRef::from_bytes([3; 16]), &verts, &tris).unwrap()
}

fn direct_tri_min_angle(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> f64 {
    let sub = |u: [f64; 3], v: [f64; 3]| [u[0] - v[0], u[1] - v[1], u[2] - v[2]];
    let dot = |u: [f64; 3], v: [f64; 3]| u[0] * v[0] + u[1] * v[1] + u[2] * v[2];
    let len = |u: [f64; 3]| dot(u, u).sqrt();
    let angle = |p: [f64; 3], q: [f64; 3], r: [f64; 3]| {
        let u = sub(q, p);
        let v = sub(r, p);
        let c = (dot(u, v) / (len(u) * len(v))).clamp(-1.0, 1.0);
        c.acos()
    };
    angle(a, b, c).min(angle(b, c, a)).min(angle(c, a, b))
}

fn nearest_rank(sorted: &[f64], p: usize) -> f64 {
    let idx = (p * sorted.len()).div_ceil(100).saturating_sub(1);
    sorted[idx]
}

#[test]
fn open_cylinder_and_multi_component_topology_and_angles_match_oracle() {
    let cyl = build_open_cylinder_mesh(32, 12);
    let q1 = mesh_quality(&cyl, DEFAULT_DEGENERATE_AREA).unwrap();
    let q2 = mesh_quality(&cyl, DEFAULT_DEGENERATE_AREA).unwrap();
    assert_eq!(q1.canonical_json().unwrap(), q2.canonical_json().unwrap());

    // Open cylinder: V = 32*13 = 416, F = 32*12*2 = 768, E = 1184 -> Euler V - E + F = 0,
    // boundary_edges = 64, 2 loops, 1 component.
    assert_eq!(q1.vertices, 32 * 13);
    assert_eq!(q1.triangles, 32 * 12 * 2);
    assert_eq!(q1.edges, 32 * 12 * 3 + 32);
    assert_eq!(q1.vertices as i64 - q1.edges as i64 + q1.triangles as i64, 0);
    assert_eq!(q1.boundary_edges, 64);
    assert_eq!(q1.boundary_loops, 2);
    assert_eq!(q1.nonmanifold_edges, 0);
    assert_eq!(q1.nonmanifold_vertices, 0);
    assert_eq!(q1.components, 1);
    assert_eq!(q1.degenerate, 0);

    // Direct angle oracle parity on a genuinely non-uniform distribution across min, p1, p5, median.
    let mut angles: Vec<f64> = (0..cyl.triangle_count())
        .map(|i| {
            let [a, b, c] = cyl.triangle(i).unwrap();
            direct_tri_min_angle(cyl.vertex(a).unwrap(), cyl.vertex(b).unwrap(), cyl.vertex(c).unwrap())
        })
        .collect();
    angles.sort_by(f64::total_cmp);
    // Ensure distribution is strictly non-uniform so nearest-rank indices are actually discriminated.
    assert!(angles[angles.len() - 1] - angles[0] > 0.1, "expected wide angle spread");
    assert!(nearest_rank(&angles, 5) > nearest_rank(&angles, 1));
    assert!(nearest_rank(&angles, 50) > nearest_rank(&angles, 5));
    let stats = &q1.min_angle;
    assert_eq!(stats.count, angles.len() as u64);
    assert!((stats.min.unwrap() - angles[0]).abs() < 1e-13, "min angle drift");
    assert!((stats.p1.unwrap() - nearest_rank(&angles, 1)).abs() < 1e-13, "p1 angle drift");
    assert!((stats.p5.unwrap() - nearest_rank(&angles, 5)).abs() < 1e-13, "p5 angle drift");
    assert!((stats.median.unwrap() - nearest_rank(&angles, 50)).abs() < 1e-13, "median angle drift");
}

#[test]
fn nonmanifold_fin_sliver_and_renumbering_invariance_hold_strictly() {
    let mut verts = Vec::new();
    let mut tris = Vec::new();
    // Component 1: 4x4 grid with an attached non-manifold fin along 2 interior edges.
    for j in 0..=4 {
        for i in 0..=4 {
            verts.push([i as f64 * 0.01, j as f64 * 0.01, 0.0]);
        }
    }
    for j in 0..4 {
        for i in 0..4 {
            let a = (j * 5 + i) as u64;
            tris.push([a, a + 1, a + 6]);
            tris.push([a, a + 6, a + 5]);
        }
    }
    let fin_apex = verts.len() as u64;
    verts.push([0.02, 0.02, 0.03]);
    // 3rd triangle sharing edge (6, 7) and (7, 8) -> 2 non-manifold edges.
    tris.push([6, 7, fin_apex]);
    tris.push([7, 8, fin_apex]);

    // Component 2: detached closed tetrahedron (Euler V - E + F = 4 - 6 + 4 = 2).
    let tet_v = [[1.0, 0.0, 0.0], [1.05, 0.0, 0.0], [1.025, 0.04, 0.0], [1.025, 0.02, 0.04]];
    let tet_t = [[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]];
    let tet_only = Mesh::from_points(FrameRef::from_bytes([4; 16]), &tet_v, &tet_t).unwrap();
    let q_tet = mesh_quality(&tet_only, DEFAULT_DEGENERATE_AREA).unwrap();
    assert_eq!(q_tet.vertices as i64 - q_tet.edges as i64 + q_tet.triangles as i64, 2);
    assert_eq!(q_tet.boundary_edges, 0);

    let base = verts.len() as u64;
    verts.extend_from_slice(&tet_v);
    tris.extend_from_slice(&[
        [base, base + 2, base + 1],
        [base, base + 1, base + 3],
        [base + 1, base + 2, base + 3],
        [base + 2, base, base + 3],
    ]);

    // Component 3: ultra-thin sliver triangle (area = 0.5 * 0.01 * 1e-17 = 5e-20 < DEFAULT_DEGENERATE_AREA = 1e-18).
    let slv = verts.len() as u64;
    verts.extend_from_slice(&[[2.0, 0.0, 0.0], [2.01, 0.0, 0.0], [2.005, 1e-17, 0.0]]);
    tris.push([slv, slv + 1, slv + 2]);

    let m = Mesh::from_points(FrameRef::from_bytes([4; 16]), &verts, &tris).unwrap();
    let q_orig = mesh_quality(&m, DEFAULT_DEGENERATE_AREA).unwrap();
    assert_eq!(q_orig.components, 3);
    assert_eq!(q_orig.nonmanifold_edges, 2);
    assert_eq!(q_orig.degenerate, 1);

    // Reverse vertex numbering must produce bit-identical canonical JSON report.
    let n = verts.len();
    let rev_verts: Vec<[f64; 3]> = verts.iter().rev().copied().collect();
    let rev_tris: Vec<[u64; 3]> = tris.iter().map(|t| t.map(|v| (n - 1) as u64 - v)).collect();
    let m_rev = Mesh::from_points(FrameRef::from_bytes([4; 16]), &rev_verts, &rev_tris).unwrap();
    let q_rev = mesh_quality(&m_rev, DEFAULT_DEGENERATE_AREA).unwrap();
    assert_eq!(q_orig.canonical_json().unwrap(), q_rev.canonical_json().unwrap());
}

fn verified(m: &Mesh) -> VerifiedMeshView<'_> {
    let v = MeshView::unflagged(m);
    v.verified(&v.digest()).unwrap()
}

#[test]
fn smooth_and_curvature_hole_fill_are_deterministic_and_close_boundary() {
    // 6x6 planar grid with central 2x2 hole removed (boundary loop of 8 edges).
    let mut verts = Vec::new();
    let mut tris = Vec::new();
    for j in 0..=6 {
        for i in 0..=6 {
            let z = 0.002 * ((i as f64) * 0.5).sin();
            verts.push([i as f64 * 0.01, j as f64 * 0.01, z]);
        }
    }
    for j in 0..6 {
        for i in 0..6 {
            if (2..4).contains(&i) && (2..4).contains(&j) {
                continue;
            }
            let a = (j * 7 + i) as u64;
            tris.push([a, a + 1, a + 8]);
            tris.push([a, a + 8, a + 7]);
        }
    }
    let m = Mesh::from_points(FrameRef::from_bytes([5; 16]), &verts, &tris).unwrap();
    let q0 = mesh_quality(&m, DEFAULT_DEGENERATE_AREA).unwrap();
    assert_eq!(q0.boundary_loops, 2); // outer + inner hole

    // Taubin smoothing determinism + clamp.
    let sp = Params {
        action: Action::Smooth { max_displacement: 0.0005, iterations: 12, lambda: 0.45, mu: -0.48 },
        selection: None,
    };
    let (s1, r1) = smooth::run(verified(&m), &sp, None).unwrap();
    let (s2, r2) = smooth::run(verified(&m), &sp, None).unwrap();
    assert_eq!(s1.mesh().vertices().x, s2.mesh().vertices().x);
    assert_eq!(s1.mesh().vertices().y, s2.mesh().vertices().y);
    assert_eq!(s1.mesh().vertices().z, s2.mesh().vertices().z);
    assert!((r1.max_displacement - r2.max_displacement).abs() == 0.0);
    assert!(r1.max_displacement <= 0.0005 + 1e-15);

    // Curvature-fair hole fill closes inner hole (perimeter 0.08 m, outer perimeter 0.24 m).
    let fp = Params {
        action: Action::Fill { which: Which::Below(0.10), shape: Shape::Curvature { max_edge_length: Some(0.012) } },
        selection: None,
    };
    let (f1, h1) = flat::fill(verified(&m), &fp).unwrap();
    let (f2, h2) = flat::fill(verified(&m), &fp).unwrap();
    assert_eq!(h1.len(), 1);
    assert_eq!(h1[0].triangles, h2[0].triangles);
    assert_eq!(f1.quality_after().boundary_loops, 1);
    assert_eq!(f1.mesh().vertices().z, f2.mesh().vertices().z);
}
