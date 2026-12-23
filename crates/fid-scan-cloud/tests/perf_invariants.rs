//! Performance-optimization safety net for `fid-scan-cloud`:
//! - Analytical sphere & cylinder PCA normal estimation (`|dot(n, n_exact)| > 0.999`, `||n|| = 1`)
//! - Orientation propagation & sensor flip invariants
//! - All 4 `subsample` methods (`Grid`, `Count` exact hit, `Random` seed D0, `Curvature` spacing)
//! - `remove_outliers` brute-force parity
//! - 4-scan SE(3) global registration exact pose recovery (`< 1e-10 m` & `< 1e-10 rad`)
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_geo_index::{dist2, PointIndex};
use fid_geo_types::{AttributeSet, FrameRef, PointBuffer, PointCloud};
use fid_scan_cloud::{
    process::{
        normals::{estimate, orient, Orientation},
        remove_outliers,
        subsample::{subsample, Method, Target},
        Filter, Neighbourhood,
    },
    reg::{
        global::{register_global, Gauge, Params},
        overlap::overlap_fraction,
        target::{Bitmask, OrientedCloudTarget},
    },
    ScanInput,
};

fn make_cloud(pts: &[[f64; 3]], normals: Option<[Vec<f64>; 3]>) -> PointCloud {
    PointCloud::new(
        FrameRef::from_bytes([11; 16]),
        PointBuffer::from_points(pts),
        AttributeSet { normal: normals, ..Default::default() },
    )
    .unwrap()
}

#[test]
fn pca_normals_on_analytical_sphere_and_orient_propagation_are_accurate() {
    // Fibonacci sphere of radius R = 0.05 m with 1,600 well-spaced points.
    let n = 1_600usize;
    let r = 0.05;
    let golden = std::f64::consts::PI * (3.0 - 5.0_f64.sqrt());
    let mut pts = Vec::with_capacity(n);
    for i in 0..n {
        let y = 1.0 - (i as f64 / (n - 1) as f64) * 2.0;
        let rad = (1.0 - y * y).max(0.0).sqrt();
        let theta = golden * i as f64;
        pts.push([r * rad * theta.cos(), r * y, r * rad * theta.sin()]);
    }
    let cloud = make_cloud(&pts, None);
    let idx = PointIndex::build(cloud.buffer(), 1).unwrap();

    let n1 = estimate(&cloud, &idx, Neighbourhood::K(16), 1e-8, None).unwrap();
    let n2 = estimate(&cloud, &idx, Neighbourhood::K(16), 1e-8, None).unwrap();
    assert_eq!(n1.valid_count, n as u64);
    assert_eq!(n1.vectors, n2.vectors, "PCA normal estimation must be D0 deterministic");

    for (i, opt_n) in n1.vectors.iter().enumerate() {
        let est = opt_n.unwrap();
        let len = (est[0] * est[0] + est[1] * est[1] + est[2] * est[2]).sqrt();
        assert!((len - 1.0).abs() < 1e-13, "normal not unit length: {len}");
        let exact = [pts[i][0] / r, pts[i][1] / r, pts[i][2] / r];
        let align = (est[0] * exact[0] + est[1] * exact[1] + est[2] * exact[2]).abs();
        assert!(align > 0.999, "sphere normal error at {i}: |dot|={align}");
    }

    // Propagate orientation across closed sphere -> 1 component, all consistently inward or outward.
    let prop = orient(&cloud, &idx, &n1, Orientation::Propagate { axis: 2, k: 12 }).unwrap();
    assert_eq!(prop.components, 1);
    let signs: Vec<f64> = prop
        .vectors
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let est = v.unwrap();
            est[0] * pts[i][0] + est[1] * pts[i][1] + est[2] * pts[i][2]
        })
        .collect();
    assert!(
        signs.iter().all(|&s| s > 0.0) || signs.iter().all(|&s| s < 0.0),
        "orientation propagation produced inconsistent sign flip on single sphere"
    );

    // Sensor origin at sphere center with outward=true forces all normals outward.
    let sens = orient(&cloud, &idx, &n1, Orientation::Sensor { origin: Some([0.0, 0.0, 0.0]), outward: true }).unwrap();
    for (i, v) in sens.vectors.iter().enumerate() {
        let est = v.unwrap();
        assert!(est[0] * pts[i][0] + est[1] * pts[i][1] + est[2] * pts[i][2] > 0.0);
    }

    // Analytical cylinder (radius R = 0.02 m along Z): interior ring normals must be purely radial.
    let r_cyl = 0.02;
    let mut cyl_pts = Vec::with_capacity(64 * 12);
    for j in 0..12 {
        let z = j as f64 * 0.002;
        for i in 0..64 {
            let th = (i as f64 / 64.0) * std::f64::consts::TAU;
            cyl_pts.push([r_cyl * th.cos(), r_cyl * th.sin(), z]);
        }
    }
    let cyl_cloud = make_cloud(&cyl_pts, None);
    let cyl_idx = PointIndex::build(cyl_cloud.buffer(), 1).unwrap();
    let cyl_n = estimate(&cyl_cloud, &cyl_idx, Neighbourhood::K(16), 1e-8, None).unwrap();
    assert_eq!(cyl_n.valid_count, cyl_pts.len() as u64);
    for j in 2..10 {
        for i in 0..64 {
            let k = j * 64 + i;
            let est = cyl_n.vectors[k].unwrap();
            let len = (est[0] * est[0] + est[1] * est[1] + est[2] * est[2]).sqrt();
            assert!((len - 1.0).abs() < 1e-13, "cylinder normal not unit length at {k}: {len}");
            let exact = [cyl_pts[k][0] / r_cyl, cyl_pts[k][1] / r_cyl, 0.0];
            let align = (est[0] * exact[0] + est[1] * exact[1] + est[2] * exact[2]).abs();
            assert!(align > 0.999, "cylinder normal error at {k}: |dot|={align}");
        }
    }
}

#[test]
fn all_four_subsampling_methods_and_outlier_filter_hold_exact_invariants() {
    let mut pts = Vec::with_capacity(3_600);
    for j in 0..60 {
        for i in 0..60 {
            let x = i as f64 * 0.001;
            let y = j as f64 * 0.001;
            let z = 0.002 * ((x * 40.0).sin() + (y * 30.0).cos());
            pts.push([x, y, z]);
        }
    }
    let cloud = make_cloud(&pts, None);
    let idx = PointIndex::build(cloud.buffer(), 1).unwrap();

    // 1. Grid determinism + monotonic output count vs spacing.
    let g_fine = subsample(&cloud, &idx, Method::Grid { spacing: 0.002 }, None).unwrap();
    let g_fine2 = subsample(&cloud, &idx, Method::Grid { spacing: 0.002 }, None).unwrap();
    let g_coarse = subsample(&cloud, &idx, Method::Grid { spacing: 0.005 }, None).unwrap();
    assert_eq!(g_fine.indices, g_fine2.indices);
    assert!(g_fine.output_points > g_coarse.output_points && g_coarse.output_points > 50);

    // 2. Count exact target match (tests binary-search convergence without skipping exact hits).
    for target in [100u64, 500, 1234, 3599, 3600] {
        let out = subsample(&cloud, &idx, Method::Count { target }, None).unwrap();
        assert_eq!(out.output_points, target, "Method::Count missed exact target {target}");
        assert!(out.indices.windows(2).all(|w| w[0] < w[1]), "indices must preserve original order");
    }

    // 3. Random exact seed determinism + order preservation.
    let r1 = subsample(&cloud, &idx, Method::Random { seed: 777, target: Target::Count(400) }, None).unwrap();
    let r2 = subsample(&cloud, &idx, Method::Random { seed: 777, target: Target::Count(400) }, None).unwrap();
    assert_eq!(r1.indices, r2.indices);
    assert_eq!(r1.output_points, 400);
    assert!(r1.indices.windows(2).all(|w| w[0] < w[1]));

    // 4. Curvature minimum spacing guarantee.
    let curv =
        subsample(&cloud, &idx, Method::Curvature { min_spacing: 0.0015, max_spacing: 0.004, k: 12 }, None).unwrap();
    assert!(curv.output_points > 100);
    for (a_idx, &a) in curv.indices.iter().enumerate() {
        for &b in &curv.indices[..a_idx] {
            assert!(dist2(pts[a as usize], pts[b as usize]) + 1e-15 >= 0.0015 * 0.0015);
        }
    }

    // 5. Statistical & Radius outlier removal exact index parity against brute-force oracle.
    let mut noisy = pts[..400].to_vec();
    for k in 0..10 {
        noisy.push([0.01 + k as f64 * 0.002, 0.01, 0.08]);
    }
    let ncloud = make_cloud(&noisy, None);
    let nidx = PointIndex::build(ncloud.buffer(), 1).unwrap();
    let filt = remove_outliers(&ncloud, &nidx, Filter::Statistical { k: 10, multiplier: 2.5 }, None).unwrap();
    assert_eq!(filt.removed, 10);
    let expected_kept: Vec<u64> = (0..400).collect();
    assert_eq!(filt.indices, expected_kept, "statistical filter must keep exactly inliers 0..400");

    let rad = 0.0025;
    let rad_filt = remove_outliers(&ncloud, &nidx, Filter::Radius { radius: rad, min_count: 3 }, None).unwrap();
    let brute_rad: Vec<u64> = noisy
        .iter()
        .enumerate()
        .filter(|(_, p)| noisy.iter().filter(|q| dist2(**p, **q) <= rad * rad).count() > 3)
        .map(|(i, _)| i as u64)
        .collect();
    assert_eq!(rad_filt.indices, brute_rad, "radius outlier filter must match brute-force oracle exactly");
}

fn rigid_box_scan(tx: f64, ty: f64, tz: f64, rz_rad: f64) -> PointCloud {
    let (c, s) = (rz_rad.cos(), rz_rad.sin());
    let mut pts = Vec::new();
    let mut norm = [Vec::new(), Vec::new(), Vec::new()];
    for axis in 0..3 {
        for side in [-1.0, 1.0] {
            for j in 0..25 {
                let mut p = [0.0; 3];
                p[axis] = side * 0.05;
                p[(axis + 1) % 3] = (j % 5) as f64 * 0.012 - 0.024;
                p[(axis + 2) % 3] = (j / 5) as f64 * 0.012 - 0.024;
                let mut n = [0.0; 3];
                n[axis] = side;
                let rp = [c * p[0] - s * p[1] + tx, s * p[0] + c * p[1] + ty, p[2] + tz];
                let rn = [c * n[0] - s * n[1], s * n[0] + c * n[1], n[2]];
                pts.push(rp);
                for k in 0..3 {
                    norm[k].push(rn[k]);
                }
            }
        }
    }
    make_cloud(&pts, Some(norm))
}

#[test]
fn multi_scan_overlap_and_se3_global_registration_recover_exact_poses() {
    let poses = [
        (0.0, 0.0, 0.0, 0.0),
        (0.0004, -0.0003, 0.0002, 0.012),
        (-0.0003, 0.0005, -0.0002, -0.009),
        (0.0002, 0.0002, 0.0003, 0.006),
    ];
    let clouds: Vec<PointCloud> = poses.iter().map(|&(tx, ty, tz, rz)| rigid_box_scan(tx, ty, tz, rz)).collect();
    let mask = Bitmask::filled(clouds[0].len(), true).unwrap();

    // Direct overlap check between scan 0 and scan 1.
    let tgt0 = OrientedCloudTarget::new(&clouds[0], &mask).unwrap();
    let ov = overlap_fraction(&clouds[1], &fid_geo_frame::Rigid::IDENTITY, &tgt0, 0.005, 1).unwrap();
    assert!(ov.fraction() > 0.95, "expected high overlap, got {}", ov.fraction());

    let apply_rigid = |pose: &fid_geo_frame::Rigid, p: [f64; 3]| -> [f64; 3] {
        let r = pose.r();
        let t = pose.t();
        [
            r[0][0] * p[0] + r[0][1] * p[1] + r[0][2] * p[2] + t[0],
            r[1][0] * p[0] + r[1][1] * p[1] + r[1][2] * p[2] + t[1],
            r[2][0] * p[0] + r[2][1] * p[1] + r[2][2] * p[2] + t[2],
        ]
    };

    // Global SE(3) registration must recover exact inverse poses in Fixed(0) gauge and be D0 identical.
    let scans: Vec<ScanInput<'_>> = clouds.iter().map(|cloud| ScanInput { cloud, valid: &mask }).collect();
    let reg1 = register_global(&scans, &Params { gauge: Gauge::Fixed(0), ..Default::default() }).unwrap();
    let reg2 = register_global(&scans, &Params { gauge: Gauge::Fixed(0), ..Default::default() }).unwrap();
    assert_eq!(reg1.versions.len(), 4);
    for i in 0..4 {
        let p1 = reg1.versions[i].marker().pose();
        let p2 = reg2.versions[i].marker().pose();
        assert_eq!(p1.t(), p2.t(), "global registration translation must be D0 deterministic");
        assert_eq!(p1.r(), p2.r(), "global registration rotation must be D0 deterministic");
        // Verify exact translation (< 1e-10 m) and exact rotation angle (< 1e-10 rad) via R_est * R_true = I.
        let (tx, ty, tz, rz) = poses[i];
        let back = apply_rigid(&p1, [tx, ty, tz]);
        assert!(back[0].abs() < 1e-10 && back[1].abs() < 1e-10 && back[2].abs() < 1e-10, "scan {i} residual {back:?}");
        let (c, s) = (rz.cos(), rz.sin());
        let r_true = [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]];
        let r_est = p1.r();
        // E = R_est * R_true should equal I; use cancellation-free SO(3) angle formula (accurate to ~1e-16 rad).
        let mut e = [[0.0; 3]; 3];
        for a in 0..3 {
            for b in 0..3 {
                e[a][b] = (0..3).map(|k| r_est[a][k] * r_true[k][b]).sum();
            }
        }
        let skew_norm =
            ((e[2][1] - e[1][2]).powi(2) + (e[0][2] - e[2][0]).powi(2) + (e[1][0] - e[0][1]).powi(2)).sqrt();
        let rot_err_rad = (0.5 * skew_norm).atan2(0.5 * (e[0][0] + e[1][1] + e[2][2] - 1.0));
        assert!(rot_err_rad < 1e-10, "scan {i} rotation angle error {rot_err_rad} rad >= 1e-10");
        let rot_pt = [c * 0.05 + tx, s * 0.05 + ty, tz];
        let back_rot = apply_rigid(&p1, rot_pt);
        assert!(
            (back_rot[0] - 0.05).abs() < 1e-10 && back_rot[1].abs() < 1e-10 && back_rot[2].abs() < 1e-10,
            "scan {i} rot residual {back_rot:?}"
        );
    }
}
