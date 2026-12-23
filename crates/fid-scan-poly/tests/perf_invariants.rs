//! Performance-optimization safety net for `fid-scan-poly`:
//! - `prepare` -> `fans` (1-thread vs 4-thread bit-identical output!) -> `stitch` -> `reconstruct_in_memory`
//! - Tangent-plane CCW orientation & 2D Delaunay empty-circumcircle verification on emitted fan triangles
//!   (directly protects the O(K^3) -> O(K log K) star optimization!)
//! - Curved saddle reconstruction manifold invariants (unique sorted triangles, edge valence <= 2)
//! - `multi::overlap::detect_overlap` brute-force oracle parity on BOTH scans and swapped scan order
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};

use fid_geo_types::{AttributeSet, FrameRef, PointBuffer, PointCloud};
use fid_scan_poly::{
    fans,
    multi::overlap::{detect_overlap, MemoryScan, PointStatus, ScanView},
    prepare, reconstruct_in_memory, stitch, FanStatus, PrepParams, ReconParams,
};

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

fn saddle_cloud(nx: usize, ny: usize, seed: u64, dx: f64) -> (PointCloud, Vec<bool>) {
    let mut rng = Rng(seed);
    let mut pts = Vec::with_capacity(nx * ny);
    let mut nx_col = Vec::with_capacity(nx * ny);
    let mut ny_col = Vec::with_capacity(nx * ny);
    let mut nz_col = Vec::with_capacity(nx * ny);
    for j in 0..ny {
        for i in 0..nx {
            let x = dx + (i as f64) * 0.002 + rng.signed() * 0.00025;
            let y = (j as f64) * 0.002 + rng.signed() * 0.00025;
            let z = 0.35 * (x * x - y * y);
            let gx = 0.70 * x;
            let gy = -0.70 * y;
            let len = (gx * gx + gy * gy + 1.0).sqrt();
            pts.push([x, y, z]);
            nx_col.push(-gx / len);
            ny_col.push(-gy / len);
            nz_col.push(1.0 / len);
        }
    }
    let mask = vec![true; pts.len()];
    let cloud = PointCloud::new(
        FrameRef::from_bytes([9; 16]),
        PointBuffer::from_points(&pts),
        AttributeSet { normal: Some([nx_col, ny_col, nz_col]), ..Default::default() },
    )
    .unwrap();
    (cloud, mask)
}

fn tangent_basis(n: [f64; 3]) -> ([f64; 3], [f64; 3]) {
    let ax = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let cross =
        |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let u_raw = cross(n, ax);
    let u_len = (u_raw[0] * u_raw[0] + u_raw[1] * u_raw[1] + u_raw[2] * u_raw[2]).sqrt();
    let u = [u_raw[0] / u_len, u_raw[1] / u_len, u_raw[2] / u_len];
    let v = cross(n, u);
    (u, v)
}

fn incircle_2d(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> f64 {
    let adx = a[0] - d[0];
    let ady = a[1] - d[1];
    let bdx = b[0] - d[0];
    let bdy = b[1] - d[1];
    let cdx = c[0] - d[0];
    let cdy = c[1] - d[1];
    let ab = adx * bdy - bdx * ady;
    let bc = bdx * cdy - cdx * bdy;
    let ca = cdx * ady - adx * cdy;
    let alift = adx * adx + ady * ady;
    let blift = bdx * bdx + bdy * bdy;
    let clift = cdx * cdx + cdy * cdy;
    alift * bc + blift * ca + clift * ab
}

#[test]
fn prepare_fans_stitch_curved_saddle_is_deterministic_delaunay_and_manifold() {
    let (cloud, mask) = saddle_cloud(20, 20, 0x5ADD_1E01, 0.0);
    let pp = PrepParams::new(0.0018);
    let vs1 = prepare(&cloud, &mask, &pp).unwrap();
    let vs2 = prepare(&cloud, &mask, &pp).unwrap();
    assert_eq!(vs1.vertices.len(), vs2.vertices.len());
    for (a, b) in vs1.vertices.iter().zip(&vs2.vertices) {
        assert_eq!(a.source, b.source);
        assert_eq!(a.position, b.position);
        assert_eq!(a.normal, b.normal);
    }

    // 1-thread vs 4-thread fan generation MUST be 100% bit-identical.
    let f1 = fans(&vs1, 0.006, 1).unwrap();
    let f4 = fans(&vs1, 0.006, 4).unwrap();
    assert_eq!(f1, f4, "multi-threaded fans must match single-threaded fans exactly");

    // Verify tangent-plane positive orientation & 2D Delaunay empty-circumcircle invariant
    // across all Ok fans against their projected neighbour set.
    let by_source: BTreeMap<u64, usize> = vs1.vertices.iter().enumerate().map(|(i, v)| (v.source, i)).collect();
    let mut ok_count = 0usize;
    let mut checked_tris = 0usize;
    for fan in &f1 {
        if fan.status != FanStatus::Ok {
            continue;
        }
        ok_count += 1;
        let cv = &vs1.vertices[by_source[&fan.centre]];
        let (u, v) = tangent_basis(cv.normal);
        let proj = |src: u64| -> [f64; 2] {
            let p = vs1.vertices[by_source[&src]].position;
            let d = [p[0] - cv.position[0], p[1] - cv.position[1], p[2] - cv.position[2]];
            [d[0] * u[0] + d[1] * u[1] + d[2] * u[2], d[0] * v[0] + d[1] * v[1] + d[2] * v[2]]
        };
        let nb_proj: Vec<(u64, [f64; 2])> = fan.neighbours.iter().map(|&s| (s, proj(s))).collect();
        for &[a, b, c] in &fan.triangles {
            assert_eq!(a, fan.centre);
            assert!(b != c && b != a && c != a);
            let pa = [0.0, 0.0];
            let pb = proj(b);
            let pc = proj(c);
            let orient = (pb[0] - pa[0]) * (pc[1] - pa[1]) - (pb[1] - pa[1]) * (pc[0] - pa[0]);
            assert!(orient > 0.0, "fan triangle [{a},{b},{c}] not CCW in tangent plane: orient={orient}");
            let scale = (pb[0] * pb[0] + pb[1] * pb[1]).max(pc[0] * pc[0] + pc[1] * pc[1]).max(1e-12);
            for &(ns, np) in &nb_proj {
                if ns == b || ns == c {
                    continue;
                }
                let ic = incircle_2d(pa, pb, pc, np);
                assert!(
                    ic <= 1e-10 * scale * scale,
                    "Delaunay empty-circumcircle violated on fan {}: tri [{a},{b},{c}] contains {ns} (ic={ic})",
                    fan.centre
                );
            }
            checked_tris += 1;
        }
    }
    assert!(ok_count > vs1.vertices.len() / 2, "too few Ok fans ({ok_count})");
    assert!(checked_tris > 1000, "expected >1000 verified Delaunay fan triangles, got {checked_tris}");

    // Stitch & verify unique triangles, no degenerates, and manifold edge valence <= 2.
    let st = stitch(&f1, &vs1, FrameRef::from_bytes([9; 16])).unwrap();
    assert!(st.mesh.triangle_count() > 200);
    let mut seen_tris: BTreeSet<[u64; 3]> = BTreeSet::new();
    let mut edge_counts: BTreeMap<[u64; 2], usize> = BTreeMap::new();
    for ti in 0..st.mesh.triangle_count() {
        let [a, b, c] = st.mesh.triangle(ti).unwrap();
        assert!(a != b && b != c && c != a, "degenerate triangle vertex repeat");
        let mut sorted = [a, b, c];
        sorted.sort_unstable();
        assert!(seen_tris.insert(sorted), "duplicate stitched triangle {sorted:?}");
        for [u, v] in [[a, b], [b, c], [c, a]] {
            let key = if u < v { [u, v] } else { [v, u] };
            *edge_counts.entry(key).or_insert(0) += 1;
        }
    }
    assert!(edge_counts.values().all(|&c| c <= 2), "stitched mesh produced non-manifold edge with valence > 2");

    // End-to-end reconstruct_in_memory matches step-by-step stitch exactly.
    let rec = reconstruct_in_memory(&cloud, &mask, &ReconParams { prep: pp, g: 0.006 }).unwrap();
    assert_eq!(rec.mesh.vertex_count(), st.mesh.vertex_count());
    assert_eq!(rec.mesh.triangle_count(), st.mesh.triangle_count());
    for vi in 0..st.mesh.vertex_count() {
        assert_eq!(rec.mesh.vertex(vi), st.mesh.vertex(vi), "vertex {vi} mismatch");
    }
    for ti in 0..st.mesh.triangle_count() {
        assert_eq!(rec.mesh.triangle(ti), st.mesh.triangle(ti), "triangle {ti} mismatch");
    }
}

#[test]
fn multi_scan_overlap_detection_matches_brute_force_on_both_scans_and_swapped_order() {
    let (c1, m1) = saddle_cloud(12, 12, 0x0A01, 0.0);
    let (c2, m2) = saddle_cloud(12, 12, 0x0A02, 0.012); // overlaps x in [0.012..0.024]
    let s1 = MemoryScan::new(&c1, &m1).unwrap();
    let s2 = MemoryScan::new(&c2, &m2).unwrap();
    let radius = 0.0035;
    let map12 = detect_overlap(&[&s1 as &dyn ScanView, &s2], radius).unwrap();
    let map12_b = detect_overlap(&[&s1 as &dyn ScanView, &s2], radius).unwrap();
    let map21 = detect_overlap(&[&s2 as &dyn ScanView, &s1], radius).unwrap();
    assert_eq!(map12.scans[0].status, map12_b.scans[0].status);
    assert_eq!(map12.scans[1].status, map12_b.scans[1].status);
    // Symmetry under scan order swap!
    assert_eq!(map12.scans[0].status, map21.scans[1].status, "overlap must be invariant to scan order");
    assert_eq!(map12.scans[1].status, map21.scans[0].status, "overlap must be invariant to scan order");

    let ov0 = map12.scans[0].status.iter().filter(|&&st| st == PointStatus::Overlapping).count();
    let ov1 = map12.scans[1].status.iter().filter(|&&st| st == PointStatus::Overlapping).count();
    assert!(ov0 > 20 && ov1 > 20, "expected substantial overlap, got ({ov0}, {ov1})");
    assert!(ov0 < c1.len() as usize && ov1 < c2.len() as usize);

    // Brute-force cross-check for EVERY point in BOTH scan 0 and scan 1 using exact OVERLAP_NORMAL_COS (0.5).
    let r2 = radius * radius;
    for (src_idx, (src, other, got_status)) in
        [(0usize, (&c1, &c2, &map12.scans[0].status)), (1usize, (&c2, &c1, &map12.scans[1].status))]
    {
        for i in 0..src.len() {
            let p = src.point(i).unwrap();
            let n = src.attributes().normal_at(i).unwrap();
            let brute_hit = (0..other.len()).any(|j| {
                let q = other.point(j).unwrap();
                let qn = other.attributes().normal_at(j).unwrap();
                let d2 = (p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2);
                let dot = n[0] * qn[0] + n[1] * qn[1] + n[2] * qn[2];
                d2 <= r2 && dot > 0.5
            });
            assert_eq!(
                got_status[i as usize] == PointStatus::Overlapping,
                brute_hit,
                "overlap mismatch at scan {src_idx} point {i}"
            );
        }
    }

    // Opposing-normal scan at identical coordinates must be classified NormalsIncompatible (dot = -1 <= 0.5).
    let pts: Vec<[f64; 3]> = (0..c1.len()).map(|i| c1.point(i).unwrap()).collect();
    let flip_n: [Vec<f64>; 3] =
        std::array::from_fn(|k| (0..c1.len()).map(|i| -c1.attributes().normal_at(i).unwrap()[k]).collect());
    let c_flip = PointCloud::new(
        FrameRef::from_bytes([9; 16]),
        PointBuffer::from_points(&pts),
        AttributeSet { normal: Some(flip_n), ..Default::default() },
    )
    .unwrap();
    let s_flip = MemoryScan::new(&c_flip, &m1).unwrap();
    let map_flip = detect_overlap(&[&s1 as &dyn ScanView, &s_flip], radius).unwrap();
    assert!(
        map_flip.scans[0].status.iter().all(|&st| st == PointStatus::NormalsIncompatible),
        "opposing normals within radius must all be NormalsIncompatible"
    );
}
