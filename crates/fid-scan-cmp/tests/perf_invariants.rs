//! Performance-optimization safety net for `fid-scan-cmp` (Target #17):
//! - Signed deviation `Method::Shortest` exact analytical parity on a closed box
//!   (positive outward and negative inward deviations, plus `NoMatch` via `BeyondDistance` and
//!   normal-angle cutoff `Angle` — guards avoiding `acos` & fused single-pass field build!)
//! - `deviation_field` 1-thread vs 4-thread bit-exact D0 digest & layout parity
//! - `DeviationField::stats()` exact min/max/mean parity against independent direct computation.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use core::sync::atomic::AtomicBool;

use fid_geo_dist::{BatchConfig, MeshTarget, SignTarget};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{AttributeSet, ElementKind, FrameRef, Mesh, PointBuffer, PointSet};
use fid_scan_cmp::{
    deviation, deviation_field, DevParams, DevStatus, FieldProvenance, Method, NoMatchReason, NominalRef,
};
use fid_types::Digest;

fn unit_box_mesh() -> (Mesh, PrimitiveBvh) {
    let verts = [
        [-0.05, -0.05, -0.05],
        [0.05, -0.05, -0.05],
        [0.05, 0.05, -0.05],
        [-0.05, 0.05, -0.05],
        [-0.05, -0.05, 0.05],
        [0.05, -0.05, 0.05],
        [0.05, 0.05, 0.05],
        [-0.05, 0.05, 0.05],
    ];
    let tris = [
        [0, 2, 1],
        [0, 3, 2],
        [4, 5, 6],
        [4, 6, 7],
        [0, 1, 5],
        [0, 5, 4],
        [2, 3, 7],
        [2, 7, 6],
        [0, 4, 7],
        [0, 7, 3],
        [1, 2, 6],
        [1, 6, 5],
    ];
    let mesh = Mesh::from_points(FrameRef::from_bytes([6; 16]), &verts, &tris).unwrap();
    let payload: Vec<u64> = (0..12).collect();
    let bvh = PrimitiveBvh::build(&mesh, &payload, 1).unwrap();
    (mesh, bvh)
}

#[test]
fn signed_deviation_shortest_normal_angle_cutoff_and_field_stats_match_oracle() {
    let (mesh, bvh) = unit_box_mesh();
    let mt = MeshTarget::new(&mesh, &bvh).unwrap();
    let st = SignTarget::new(mt).unwrap();
    let nom = NominalRef::Mesh(&st);

    // 1. Exact point-level checks: outward (+2 mm), inward (-1.5 mm), beyond max_distance, and normal-angle rejection.
    let params = DevParams { method: Method::Shortest, max_distance: 0.005, max_angle: 0.5 };
    let r_out = deviation([0.0, 0.0, 0.052], Some([0.0, 0.0, 1.0]), nom, &params).unwrap();
    let r_in = deviation([0.0, 0.0, 0.0485], Some([0.0, 0.0, 1.0]), nom, &params).unwrap();
    let r_far = deviation([0.0, 0.0, 0.070], Some([0.0, 0.0, 1.0]), nom, &params).unwrap();
    // 60 deg tilt (> 0.5 rad = 28.6 deg) must fail normal-angle gate; 20 deg tilt (< 0.5 rad) must pass.
    let a60 = 60.0_f64.to_radians();
    let a20 = 20.0_f64.to_radians();
    let r_bad_ang = deviation([0.0, 0.0, 0.051], Some([a60.sin(), 0.0, a60.cos()]), nom, &params).unwrap();
    let r_ok_ang = deviation([0.0, 0.0, 0.051], Some([a20.sin(), 0.0, a20.cos()]), nom, &params).unwrap();

    assert!(matches!(r_out, fid_scan_cmp::DevResult::Valid(d) if (d - 0.002).abs() <= 1e-14));
    assert!(matches!(r_in, fid_scan_cmp::DevResult::Valid(d) if (d + 0.0015).abs() <= 1e-14));
    assert!(matches!(r_far, fid_scan_cmp::DevResult::NoMatch(NoMatchReason::BeyondDistance)));
    assert!(matches!(r_bad_ang, fid_scan_cmp::DevResult::NoMatch(NoMatchReason::Angle)));
    assert!(matches!(r_ok_ang, fid_scan_cmp::DevResult::Valid(d) if (d - 0.001).abs() <= 1e-14));

    // 2. Batch DeviationField across 400 points (mix of +dev, -dev, max_distance & angle rejects).
    let mut pts = Vec::with_capacity(400);
    let mut nx = Vec::with_capacity(400);
    let mut ny = Vec::with_capacity(400);
    let mut nz = Vec::with_capacity(400);
    let mut expected_valid = Vec::new();
    let mut expected_per_point = Vec::with_capacity(400);
    for i in 0..400usize {
        let u = ((i % 20) as f64 - 9.5) * 0.003;
        let v = ((i / 20) as f64 - 9.5) * 0.003;
        if i % 25 == 0 {
            pts.push([u, v, 0.075]); // beyond max_distance
            nx.push(0.0);
            ny.push(0.0);
            nz.push(1.0);
            expected_per_point.push((DevStatus::NoMatch, None));
        } else if i % 25 == 1 {
            pts.push([u, v, 0.051]); // opposing normal
            nx.push(0.0);
            ny.push(0.0);
            nz.push(-1.0);
            expected_per_point.push((DevStatus::NoMatch, None));
        } else {
            let d = ((i % 17) as f64 - 8.0) * 0.0002; // -1.6 mm .. +1.6 mm
            pts.push([u, v, 0.05 + d]);
            nx.push(0.0);
            ny.push(0.0);
            nz.push(1.0);
            expected_valid.push(d);
            expected_per_point.push((DevStatus::Valid, Some(d)));
        }
    }
    let ps = PointSet::new(
        FrameRef::from_bytes([6; 16]),
        PointBuffer::from_points(&pts),
        AttributeSet { normal: Some([nx, ny, nz]), ..Default::default() },
    )
    .unwrap();
    let prov = FieldProvenance {
        method: Method::Shortest,
        max_distance_m: 0.005,
        max_angle_rad: 0.5,
        alignment_id: "align-1".into(),
        alignment_digest: Digest::from_bytes([1; 32]),
        actual_digest: Digest::from_bytes([2; 32]),
        nominal_digest: Digest::from_bytes([3; 32]),
        nominal_kind: ElementKind::Mesh,
        actual_selection: None,
        nominal_selection: None,
        algorithm_id: fid_kci::AlgorithmId::parse("scan.cmp_dev.shortest@1.0.0").unwrap(),
        kernel_version: "0.0.1".into(),
    };
    let cancel = AtomicBool::new(false);
    let f1 = deviation_field(&ps, nom, prov.clone(), &BatchConfig { threads: 1, block: 64 }, &cancel).unwrap();
    let f4 = deviation_field(&ps, nom, prov, &BatchConfig { threads: 4, block: 64 }, &cancel).unwrap();
    assert_eq!(f1.digest(), f4.digest(), "1-thread vs 4-thread DeviationField digest diverged");
    assert_eq!(f1.values(), f4.values());
    assert_eq!(f1.statuses(), f4.statuses());

    // Verify every single point's status & signed deviation (catches index permutation / sign-flip bugs!).
    for (i, &(exp_st, exp_val)) in expected_per_point.iter().enumerate() {
        assert_eq!(f1.status(i), Some(exp_st), "point {i} status mismatch");
        match exp_val {
            Some(d) => {
                let got = f1.value(i).expect("valid point must carry a deviation value");
                assert!((got - d).abs() <= 1e-14, "point {i} deviation drift: got={got}, exp={d}");
            }
            None => {
                assert_eq!(f1.value(i), None, "NoMatch point {i} value(i) must be None");
                assert_eq!(f1.values()[i].to_bits(), 0.0_f64.to_bits(), "NoMatch raw slot {i} must be +0.0");
            }
        }
    }
    let valid_count = f1.statuses().iter().filter(|&&s| s == DevStatus::Valid).count();
    assert_eq!(valid_count, expected_valid.len());
    let stats = f1.stats().unwrap();
    assert_eq!(stats.valid, expected_valid.len() as u64);
    assert_eq!(stats.no_match, (400 - expected_valid.len()) as u64);
    let exp_min = expected_valid.iter().copied().fold(f64::INFINITY, f64::min);
    let exp_max = expected_valid.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let exp_mean = expected_valid.iter().sum::<f64>() / expected_valid.len() as f64;
    assert!((stats.min.unwrap() - exp_min).abs() <= 1e-14);
    assert!((stats.max.unwrap() - exp_max).abs() <= 1e-14);
    assert!((stats.mean.unwrap() - exp_mean).abs() <= 1e-14);
}
