#![allow(clippy::unwrap_used)]
use fid_scan_cmp::{band::*, DevStatus};
use fid_types::Digest;
use std::sync::atomic::AtomicBool;
#[test]
fn exact_ramp_edges_and_no_data() {
    let edges = vec![-0.0003, -0.0001, 0.0001, 0.0003];
    let b = BandSet::new(edges, None, None).unwrap();
    let vals = (-5000..=5000).map(|i| i as f64 / 1e7).collect::<Vec<_>>();
    let mut status = vec![DevStatus::Valid; vals.len()];
    let run = |status: &[DevStatus]| {
        surface_bin(
            ScalarField { digest: Digest::TOMBSTONE, values: &vals, status, weights: None },
            &b,
            None,
            &AtomicBool::new(false),
        )
        .unwrap()
    };
    let result = run(&status);
    assert_eq!(result.summary.iter().map(|s| s.count).collect::<Vec<_>>(), [2001, 2000, 2000, 2000, 2000]);
    assert_eq!(result.canonical_json(), run(&status).canonical_json());
    status[..100].fill(DevStatus::NoMatch);
    let other = run(&status);
    assert_eq!(other.no_data_count, 100);
    assert!((other.summary.iter().map(|s| s.fraction).sum::<f64>() - 1.).abs() < 1e-12);
    assert_eq!(BandSet::new(vec![0.1, 0.1], None, None), Err(Error::BadBandSet));
}
#[test]
fn uneven_tessellation_balances_area() {
    let mut pts = vec![];
    let mut tris = vec![];
    for i in 0..4 {
        let a = pts.len() as u64;
        let x = i as f64 * 4.;
        pts.extend([[x, 0., 0.], [x + if i == 0 { 3. } else { 1. }, 0., 0.], [x, 1., 0.]]);
        tris.push([a, a + 1, a + 2]);
    }
    let m = fid_geo_types::Mesh::from_points(fid_geo_types::FrameRef::from_bytes([2; 16]), &pts, &tris).unwrap();
    let w = vertex_weights(&m).unwrap();
    let mut vals = [-0.0002; 12];
    vals[..3].fill(0.0002);
    let f =
        ScalarField { digest: Digest::TOMBSTONE, values: &vals, status: &[DevStatus::Valid; 12], weights: Some(&w) };
    let b = BandSet::new(vec![0.], None, None).unwrap();
    let result = surface_bin(f, &b, None, &AtomicBool::new(false)).unwrap();
    for row in result.summary {
        assert!((row.fraction - 0.5).abs() < 1e-12);
    }
}
