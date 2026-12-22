//! Acceptance tests of SCAN.POLY.MULTI.REDUCE on two synthetic scans of a plate that share the strip
//! x in [10, 30] mm. Expected results follow from how the scans were made.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_geo_types::{AttributeSet, FrameRef, PointBuffer, PointCloud};
use fid_scan_poly::multi::reduce::{reduce, Reduced, Rule, SensedScan};
use fid_scan_poly::{detect_overlap, MemoryScan, OverlapMap};

const SPACING: f64 = 0.00025;
const D: f64 = 0.0015;

/// Points every 0.25 mm from `x0`, 121 along x and 24 along y, off z = 0 by `noise` times a value in
/// [-1, 1] that a multiplicative generator makes from `seed`.
fn sheet(x0: f64, noise: f64, seed: u64) -> PointCloud {
    let mut state = seed;
    let mut z = || {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        noise * ((state >> 33) as f64 / (1u64 << 30) as f64 - 1.)
    };
    let points: Vec<[f64; 3]> =
        (0..24 * 121).map(|k| [x0 + SPACING * (k % 121) as f64, SPACING * (k / 121) as f64, z()]).collect();
    let n = points.len();
    let attrs = AttributeSet { normal: Some([vec![0.; n], vec![0.; n], vec![1.; n]]), ..Default::default() };
    PointCloud::new(FrameRef::from_bytes([7; 16]), PointBuffer::from_points(&points), attrs).unwrap()
}

fn run(clouds: [&PointCloud; 2], origins: [Option<[f64; 3]>; 2], rule: Rule, d: f64) -> (OverlapMap, Reduced) {
    let valid = clouds.map(|c| vec![true; c.len() as usize]);
    let views = [MemoryScan::new(clouds[0], &valid[0]).unwrap(), MemoryScan::new(clouds[1], &valid[1]).unwrap()];
    let map = detect_overlap(&[&views[0], &views[1]], d).unwrap();
    let sensed = [0, 1].map(|k| SensedScan { view: &views[k], origin: origins[k] });
    let out = reduce(&sensed, &map, rule).unwrap();
    assert_eq!(out, reduce(&sensed, &map, rule).unwrap());
    (map, out)
}

/// `win` keeps everything; the other scan loses exactly its overlapping points in cells `win` reaches.
fn check(clouds: [&PointCloud; 2], (map, out): (OverlapMap, Reduced), win: usize) {
    let lose = 1 - win;
    let cell = |c: &PointCloud, i: u64| {
        let p = c.point(i).unwrap();
        [0, 1, 2].map(|k| ((p[k] - out.grid_origin[k]) / D).floor() as i64)
    };
    let reached: Vec<[i64; 3]> = (0..clouds[win].len()).map(|i| cell(clouds[win], i)).collect();
    assert_eq!(out.kept[win], (0..clouds[win].len()).collect::<Vec<_>>());
    let expected: Vec<u64> = (0..clouds[lose].len())
        .filter(|&i| {
            !(map.scans[lose].sets.contains(i as usize, win as u32).unwrap()
                && reached.contains(&cell(clouds[lose], i)))
        })
        .collect();
    assert_eq!(out.kept[lose], expected);
    // Well inside the strip nothing of the losing scan is left.
    assert!(out.kept[lose].iter().all(|&i| {
        let x = clouds[lose].point(i).unwrap()[0];
        !(0.01 + D..=0.03 - D).contains(&x)
    }));
    for k in 0..2 {
        assert_eq!(out.contributions[k].kept, out.kept[k].len() as u64);
        assert_eq!(out.contributions[k].kept + out.contributions[k].discarded, clouds[k].len());
    }
    // The strip is 20 mm of the losing scan's 30 mm.
    let share = out.contributions[lose].discarded as f64 / clouds[lose].len() as f64;
    assert!((0.6..0.72).contains(&share), "{share}");
    assert_eq!((out.unscored_cells, out.d), (0, D));
}

#[test]
fn the_quieter_scan_is_kept_whichever_comes_first() {
    let (quiet, loud) = (sheet(0., 1e-5, 1), sheet(0.01, 3e-5, 2));
    check([&quiet, &loud], run([&quiet, &loud], [None; 2], Rule::LocalNoise, D), 0);
    check([&loud, &quiet], run([&loud, &quiet], [None; 2], Rule::LocalNoise, D), 1);
}

#[test]
fn the_head_on_and_the_nearer_scan_are_kept() {
    let (a, b) = (sheet(0., 1e-5, 1), sheet(0.01, 1e-5, 2));
    // Scan 0 looks at the middle of the strip from 70 degrees off its normal, scan 1 head-on.
    let (sin, cos) = 70f64.to_radians().sin_cos();
    let slanted = Some([0.02 + 0.5 * sin, 0.003, 0.5 * cos]);
    let head_on = Some([0.02, 0.003, 0.8]);
    check([&a, &b], run([&a, &b], [slanted, head_on], Rule::IncidenceAngle, D), 1);
    // The slanted sensor is the nearer one.
    check([&a, &b], run([&a, &b], [slanted, head_on], Rule::SensorDistance, D), 0);
}

#[test]
fn what_cannot_be_decided_is_refused_or_counted() {
    assert_eq!(Rule::named(None).unwrap_err().code(), "scan.poly.rule_required");
    assert_eq!(Rule::named(Some("best")).unwrap_err().code(), "scan.poly.invalid_parameter");
    for r in [Rule::IncidenceAngle, Rule::SensorDistance, Rule::LocalNoise] {
        assert_eq!(Rule::named(Some(r.as_str())).unwrap(), r);
    }
    let (a, b) = (sheet(0., 1e-5, 1), sheet(0.01, 3e-5, 2));
    let valid = vec![true; a.len() as usize];
    let views = [MemoryScan::new(&a, &valid).unwrap(), MemoryScan::new(&b, &valid).unwrap()];
    let map = detect_overlap(&[&views[0], &views[1]], D).unwrap();
    let sensed =
        [SensedScan { view: &views[0], origin: Some([0., 0., 1.]) }, SensedScan { view: &views[1], origin: None }];
    for rule in [Rule::SensorDistance, Rule::IncidenceAngle] {
        assert_eq!(reduce(&sensed, &map, rule).unwrap_err().code(), "scan.cloud.missing_sensor_origin");
    }
    assert_eq!(reduce(&sensed[..1], &map, Rule::LocalNoise).unwrap_err().code(), "scan.poly.invalid_parameter");
    // Cells of 0.2 mm hold one point of a scan: no plane, so the first scan is kept though it is noisier.
    let (_, small) = run([&b, &a], [None; 2], Rule::LocalNoise, 0.0002);
    assert!(small.unscored_cells > 1000);
    assert_eq!(small.kept[0].len(), 24 * 121);
}
