#![allow(clippy::unwrap_used)]
use fid_geo_index::{dist2, PointIndex};
use fid_geo_types::{digest_point_cloud, AttributeSet, PointBuffer, PointCloud};
use fid_scan_cloud::process::{normals::*, subsample::*, *};
fn make(points: Vec<V3>) -> PointCloud {
    let quality = Some((0..points.len()).map(|i| i as u16).collect());
    PointCloud::new(
        fid_geo_types::FrameRef::from_bytes([1; 16]),
        PointBuffer::from_points(&points),
        AttributeSet { quality, ..Default::default() },
    )
    .unwrap()
}
fn plate() -> Vec<V3> {
    (0..2500).map(|i| [(i % 50) as f64 * 0.001, (i / 50) as f64 * 0.001, 0.]).collect()
}
#[test]
fn radius_oracle_and_statistical_filter() {
    let mut pts = plate();
    pts.extend((0..20).map(|i| [i as f64 * 0.002, 0., 0.02]));
    let cloud = make(pts.clone());
    let input = digest_point_cloud(&cloud);
    let q = PointIndex::build(cloud.buffer(), 1).unwrap();
    let s = remove_outliers(&cloud, &q, Filter::Statistical { k: 16, multiplier: 2. }, None).unwrap();
    assert_eq!(s.removed, 20);
    assert_eq!(s.input_points, s.removed + s.output_points);
    let r = 0.0015;
    let expected: Vec<_> = pts
        .iter()
        .enumerate()
        .filter(|(_, p)| pts.iter().filter(|v| dist2(**p, **v) <= r * r).count() > 4)
        .map(|(i, _)| i as u64)
        .collect();
    let actual = remove_outliers(&cloud, &q, Filter::Radius { radius: r, min_count: 4 }, None).unwrap();
    assert_eq!(actual.indices, expected);
    assert_eq!(digest_point_cloud(&cloud), input);
    assert_eq!(
        remove_outliers(&cloud, &q, Filter::Statistical { k: 0, multiplier: 2. }, None).unwrap_err(),
        Error::InvalidParameter
    );
}

#[test]
fn subsampling_preserves_original_order_attributes_and_exclusions() {
    let cloud = make(plate());
    let q = PointIndex::build(cloud.buffer(), 1).unwrap();
    let run = |method| subsample(&cloud, &q, method, None).unwrap();
    let grid = run(Method::Grid { spacing: 0.002 });
    assert_eq!(grid.output_points, 625);
    for (i, &id) in grid.indices.iter().enumerate() {
        assert_eq!(grid.cloud.attributes().quality.as_ref().unwrap()[i], id as u16);
    }
    assert_eq!(run(Method::Count { target: 317 }).output_points, 317);
    assert_eq!(run(Method::Count { target: 3000 }).output_points, 2500);
    let random = |seed| run(Method::Random { seed, target: Target::Count(47) }).indices;
    assert_eq!(random(42), random(42));
    assert_ne!(random(42), random(43));
    let sparse = run(Method::Curvature { min_spacing: 0.001, max_spacing: 0.004, k: 16 });
    for (i, &a) in sparse.indices.iter().enumerate() {
        for &b in &sparse.indices[..i] {
            assert!(dist2(cloud.point(a).unwrap(), cloud.point(b).unwrap()) >= 0.004 * 0.004);
        }
    }
    let mask: Vec<_> = (0..2500).map(|i| i < 100).collect();
    assert_eq!(subsample(&cloud, &q, Method::Count { target: 20 }, Some(&mask)).unwrap().output_points, 2420);
}

#[test]
fn pca_validity_and_component_orientations() {
    let mut pts = plate();
    pts.extend(plate().into_iter().map(|[x, y, z]| [x, y, z + 1.]));
    let c = make(pts);
    let q = PointIndex::build(c.buffer(), 1).unwrap();
    let n = estimate(&c, &q, Neighbourhood::K(12), 1e-6, None).unwrap();
    assert_eq!(n.valid_count, c.len());
    assert_eq!(n.dense(&c).unwrap().attributes().normal_at(1), Some([0., 0., 1.]));
    let oriented = orient(&c, &q, &n, Orientation::Propagate { axis: 2, k: 8 }).unwrap();
    assert_eq!(oriented.components, 2);
    let sensor = orient(&c, &q, &n, Orientation::Sensor { origin: Some([0., 0., 0.5]), outward: true }).unwrap();
    assert_eq!(sensor.flipped, 2500);
    let c = make((0..50).map(|i| [i as f64, 0., 0.]).chain([[300., 0., 0.], [350., 0., 0.], [400., 0., 0.]]).collect());
    let q = PointIndex::build(c.buffer(), 1).unwrap();
    let degenerate = estimate(&c, &q, Neighbourhood::Radius(5.), 1e-6, None).unwrap();
    assert_eq!(degenerate.invalid_count, 53);
    assert!(degenerate.vectors.iter().all(Option::is_none));
}
