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

#[test]
fn both_local_radii_hold_on_a_two_mm_cylindrical_fillet() {
    check_fillet(5);
    // A second seed exercises the case where the raw and adjusted orders disagree.
    check_fillet(13);
}

fn check_fillet(seed: u64) {
    // Sample two tangent 16 mm faces joined by a quarter cylinder. Small
    // seeded offsets within cells avoid regular-grid nearest-neighbour ties.
    use fid_num::rng::{Address, Cursor};
    let mut rng = Cursor::new(Address { seed, stream: 0 }, 0);
    let mut points = Vec::new();
    let mut fillet = Vec::new();
    let radius = 0.002;
    let arc = radius * std::f64::consts::FRAC_PI_2;
    let width = 0.016;
    for row in 0..64 {
        for col in 0..112 {
            let u = (col as f64 + 0.45 + 0.1 * rng.uniform_f64()) * (2. * width + arc) / 112. - width;
            let y = (row as f64 + 0.45 + 0.1 * rng.uniform_f64()) * 0.0003125;
            let (x, z) = if u < 0. {
                (u, 0.)
            } else if u > arc {
                (radius, radius + u - arc)
            } else {
                let (s, c) = (u / radius).sin_cos();
                (radius * s, radius * (1. - c))
            };
            points.push([x, y, z]);
            fillet.push((0.0..=arc).contains(&u));
        }
    }
    let c = make(points);
    let q = PointIndex::build(c.buffer(), 1).unwrap();
    let sample = subsample(&c, &q, Method::Curvature { min_spacing: 0.0005, max_spacing: 0.004, k: 16 }, None).unwrap();

    // Compute the spacing independently from each retained point's original
    // 16 neighbours. Use the population covariance and independently recover
    // its trace, not the spacing used for the acceptance test.
    let spacing = |id: u64| {
        use fid_num::la::{sym_eig, Mat};
        let neighbours = q
            .knn(c.point(id).unwrap(), 17)
            .unwrap()
            .into_iter()
            .filter(|v| v.index != id)
            .take(16)
            .map(|v| c.point(v.index).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(neighbours.len(), 16);
        let mean: V3 = std::array::from_fn(|k| neighbours.iter().map(|p| p[k]).sum::<f64>() / 16.);
        let cov: [[f64; 3]; 3] = std::array::from_fn(|i| {
            std::array::from_fn(|j| neighbours.iter().map(|p| (p[i] - mean[i]) * (p[j] - mean[j])).sum::<f64>() / 16.)
        });
        let smallest = sym_eig(&Mat::from_rows(&cov).unwrap(), 1e-14).unwrap().values()[0];
        let trace = cov[0][0] + cov[1][1] + cov[2][2];
        let v = smallest.max(0.) / trace;
        let fraction = (3. * v * (0.004 * 0.004 / trace).max(1.)).min(1.);
        0.004 - fraction * (0.004 - 0.0005)
    };
    let radii = sample.indices.iter().copied().map(spacing).collect::<Vec<_>>();
    let mut curved = 0;
    for (i, &id) in sample.indices.iter().enumerate() {
        let p = c.point(id).unwrap();
        curved += usize::from(fillet[id as usize]);
        for (j, &other) in sample.indices[..i].iter().enumerate() {
            let b = c.point(other).unwrap();
            let min_distance = radii[i].max(radii[j]);
            assert!(dist2(p, b).sqrt() + 1e-12 >= min_distance, "{p:?}, {b:?} need {min_distance} m");
        }
    }
    let flats = sample.indices.len() - curved;
    assert!(flats > 0 && curved > 0);
    assert!(radii.iter().any(|s| *s < 0.003999));
    // The two regions share the same length along the cylinder axis.
    let density_ratio = (curved as f64 / arc) / (flats as f64 / (2. * width));
    eprintln!("two-mm fillet seed {seed}: {curved} curved, {flats} flat, density ratio {density_ratio}");
    assert!(density_ratio >= 4., "AC-4 needs at least 4x, got {density_ratio}");
}
