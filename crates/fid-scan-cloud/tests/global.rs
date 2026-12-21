#![allow(clippy::unwrap_used)]
use fid_geo_types::{AttributeSet, PointBuffer, PointCloud};
use fid_scan_cloud::{reg::global::*, Bitmask, ScanInput};

fn box_scan(dx: f64) -> PointCloud {
    let mut pts = Vec::new();
    let mut normal = [Vec::new(), Vec::new(), Vec::new()];
    for axis in 0..3 {
        for side in [-1., 1.] {
            for j in 0..25 {
                let mut p = [0.; 3];
                p[axis] = side * 0.05;
                p[(axis + 1) % 3] = (j % 5) as f64 * 0.009 - 0.018;
                p[(axis + 2) % 3] = (j / 5) as f64 * 0.009 - 0.018;
                p[0] += dx;
                pts.push(p);
                for (k, col) in normal.iter_mut().enumerate() {
                    col.push(if axis == k { side } else { 0. });
                }
            }
        }
    }
    PointCloud::new(
        fid_geo_types::FrameRef::from_bytes([1; 16]),
        PointBuffer::from_points(&pts),
        AttributeSet { normal: Some(normal), ..Default::default() },
    )
    .unwrap()
}

#[test]
fn joint_solve_across_block_qr_boundary_and_both_gauges() {
    let clouds: Vec<_> = (0..6).map(|i| box_scan(i as f64 * 0.0002)).collect();
    let mask = Bitmask::filled(clouds[0].len(), true).unwrap();
    let scans: Vec<_> = clouds.iter().map(|cloud| ScanInput { cloud, valid: &mask }).collect();
    let fixed = register_global(&scans, &Params::default()).unwrap();
    assert_eq!(fixed.versions.len(), scans.len());
    let group = register_global(&scans, &Params { gauge: Gauge::GroupFrame, ..Default::default() }).unwrap();
    for (i, v) in fixed.versions.iter().enumerate() {
        assert_eq!(v.marker().group_id(), fixed.report.group_id());
        assert!((v.marker().pose().t()[0] + i as f64 * 0.0002).abs() < 1e-10);
        assert!((group.versions[i].marker().pose().t()[0] - v.marker().pose().t()[0] - 0.0005).abs() < 1e-10);
    }
    for k in 0..6 {
        assert!(group.last_steps.iter().map(|s| s[k]).sum::<f64>().abs() < 1e-12);
    }
}

#[test]
fn refuses_disconnected_islands() {
    let clouds = [0., 0.0001, 1., 1.0001].map(box_scan);
    let mask = Bitmask::filled(clouds[0].len(), true).unwrap();
    let scans: Vec<_> = clouds.iter().map(|cloud| ScanInput { cloud, valid: &mask }).collect();
    assert!(
        matches!(register_global(&scans,&Params::default()),Err(Error::Disconnected(groups)) if groups==[vec![0,1],vec![2,3]])
    );
}
