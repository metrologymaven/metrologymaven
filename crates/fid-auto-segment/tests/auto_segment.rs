//! End-to-end verification of `fid-auto-segment`: multi-primitive mechanical assembly recall
//! (`>= 99%`) & `<= 0.01 pm` certified `fid-fit` residuals, disconnected coplanar pad splitting,
//! Occam anti-degeneracy, noisy industrial scans with gross outliers, D2 bit-exactness, and
//! fail-closed validation.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use core::f64::consts::PI;

use fid_auto_segment::{segment, EnabledPrimitives, PrimitiveKind, SegmentError, SegmentParams, V3};
use fid_fit::contract::FittedFeature;

fn normalize(v: V3) -> V3 {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    [v[0] / n, v[1] / n, v[2] / n]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn ortho_basis(axis: V3) -> (V3, V3) {
    let up = if axis[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let e1 = normalize(cross(axis, up));
    let e2 = normalize(cross(axis, e1));
    (e1, e2)
}

fn gen_plane_grid(origin: V3, u_dir: V3, v_dir: V3, lu: f64, lv: f64, nu: usize, nv: usize) -> Vec<V3> {
    let mut pts = Vec::with_capacity(nu * nv);
    for iu in 0..nu {
        let su = ((iu as f64) / ((nu - 1) as f64) - 0.5) * lu;
        for iv in 0..nv {
            let sv = ((iv as f64) / ((nv - 1) as f64) - 0.5) * lv;
            pts.push([
                origin[0] + su * u_dir[0] + sv * v_dir[0],
                origin[1] + su * u_dir[1] + sv * v_dir[1],
                origin[2] + su * u_dir[2] + sv * v_dir[2],
            ]);
        }
    }
    pts
}

fn gen_sphere(center: V3, radius: f64, n_lat: usize, n_lon: usize) -> Vec<V3> {
    let mut pts = Vec::with_capacity((n_lat - 1) * n_lon);
    for il in 1..n_lat {
        let theta = PI * (il as f64) / (n_lat as f64);
        let st = theta.sin();
        let ct = theta.cos();
        for jl in 0..n_lon {
            let phi = 2.0 * PI * (jl as f64) / (n_lon as f64);
            pts.push([
                center[0] + radius * st * phi.cos(),
                center[1] + radius * st * phi.sin(),
                center[2] + radius * ct,
            ]);
        }
    }
    pts
}

fn gen_cylinder(anchor: V3, axis: V3, radius: f64, length: f64, n_z: usize, n_th: usize) -> Vec<V3> {
    let d = normalize(axis);
    let (e1, e2) = ortho_basis(d);
    let mut pts = Vec::with_capacity(n_z * n_th);
    for iz in 0..n_z {
        let h = ((iz as f64) / ((n_z - 1) as f64) - 0.5) * length;
        for it in 0..n_th {
            let th = 2.0 * PI * (it as f64) / (n_th as f64);
            let ct = th.cos();
            let st = th.sin();
            pts.push([
                anchor[0] + h * d[0] + radius * (ct * e1[0] + st * e2[0]),
                anchor[1] + h * d[1] + radius * (ct * e1[1] + st * e2[1]),
                anchor[2] + h * d[2] + radius * (ct * e1[2] + st * e2[2]),
            ]);
        }
    }
    pts
}

fn gen_cone(apex: V3, axis: V3, half_angle_rad: f64, t_min: f64, t_max: f64, n_t: usize, n_th: usize) -> Vec<V3> {
    let d = normalize(axis);
    let (e1, e2) = ortho_basis(d);
    let tan_a = half_angle_rad.tan();
    let mut pts = Vec::with_capacity(n_t * n_th);
    for iz in 0..n_t {
        let t = t_min + (t_max - t_min) * ((iz as f64) / ((n_t - 1) as f64));
        let r = t * tan_a;
        for it in 0..n_th {
            let th = 2.0 * PI * (it as f64) / (n_th as f64);
            let ct = th.cos();
            let st = th.sin();
            pts.push([
                apex[0] + t * d[0] + r * (ct * e1[0] + st * e2[0]),
                apex[1] + t * d[1] + r * (ct * e1[1] + st * e2[1]),
                apex[2] + t * d[2] + r * (ct * e1[2] + st * e2[2]),
            ]);
        }
    }
    pts
}

#[test]
fn multi_primitive_mechanical_assembly_recall_and_sub_picometre_certification() {
    // Build a 5-primitive mechanical metrology assembly spanning all 4 primitive types at
    // well-separated locations and arbitrary tilted axes (zero caller normals provided!).
    let mut pts: Vec<V3> = Vec::new();

    // 1. Datum Plane A (z = 0, 225 pts)
    pts.extend(gen_plane_grid([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 0.050, 0.050, 15, 15));
    // 2. Datum Plane B (x = 0.095, 196 pts)
    pts.extend(gen_plane_grid([0.095, 0.0, 0.045], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], 0.045, 0.045, 14, 14));
    // 3. Tilted Cylinder (r = 14 mm, 288 pts)
    let cyl_axis = normalize([0.22, -0.31, 0.925]);
    let cyl_r = 0.014;
    pts.extend(gen_cylinder([-0.055, -0.050, 0.042], cyl_axis, cyl_r, 0.044, 12, 24));
    // 4. Tooling Sphere (r = 16 mm, 264 pts)
    let sph_c = [-0.052, 0.052, 0.045];
    let sph_r = 0.016;
    pts.extend(gen_sphere(sph_c, sph_r, 12, 24));
    // 5. Tilted Tapered Cone (half_angle = 24 deg, 288 pts)
    let cone_axis = normalize([-0.24, 0.19, 0.952]);
    let cone_apex = [0.048, -0.055, 0.010];
    let cone_alpha = 24.0 * (PI / 180.0);
    pts.extend(gen_cone(cone_apex, cone_axis, cone_alpha, 0.018, 0.055, 12, 24));

    let params = SegmentParams {
        distance_tol: 2.5e-4,
        max_certified_residual: 5e-4,
        normal_tol_rad: 12.0 * (PI / 180.0),
        k_neighbors: 16,
        min_segment_points: 60,
        max_segments: 10,
        ransac_iterations: 2_500,
        connectivity_radius: Some(0.015),
        ..SegmentParams::default()
    };

    let report = segment(&pts, None, &params, 42).expect("segment 5-primitive assembly");
    assert_eq!(
        report.segments.len(),
        5,
        "expected exactly 5 certified primitives, got {}: {:?}",
        report.segments.len(),
        report.segments.iter().map(|s| (s.kind, s.point_indices.len(), s.fit.stats.rms)).collect::<Vec<_>>()
    );
    assert!(
        report.assigned_fraction() >= 0.99,
        "recall must be >= 99%, got {:.4}% (unassigned={})",
        report.assigned_fraction() * 100.0,
        report.unassigned.len()
    );

    let mut n_plane = 0usize;
    let mut n_sphere = 0usize;
    let mut n_cyl = 0usize;
    let mut n_cone = 0usize;
    for seg in &report.segments {
        // Every single certified primitive on the noise-free assembly must achieve <= 0.01 pm!
        assert!(seg.fit.stats.rms <= 1e-14, "{:?} certified RMS {:e} m exceeded 0.01 pm!", seg.kind, seg.fit.stats.rms);
        match (&seg.kind, &seg.fit.feature) {
            (PrimitiveKind::Plane, FittedFeature::Plane { .. }) => n_plane += 1,
            (PrimitiveKind::Sphere, FittedFeature::Sphere { c, r }) => {
                n_sphere += 1;
                assert!((*r - sph_r).abs() <= 1e-12, "sphere r err {:e}", (*r - sph_r).abs());
                let dc = ((c[0] - sph_c[0]).powi(2) + (c[1] - sph_c[1]).powi(2) + (c[2] - sph_c[2]).powi(2)).sqrt();
                assert!(dc <= 1e-12, "sphere center err {dc:e}");
            }
            (PrimitiveKind::Cylinder, FittedFeature::Cylinder { d, r, .. }) => {
                n_cyl += 1;
                assert!((*r - cyl_r).abs() <= 1e-12, "cyl r err {:e}", (*r - cyl_r).abs());
                assert!(dot(*d, cyl_axis).abs() >= 1.0 - 1e-12, "cyl axis mismatch");
            }
            (PrimitiveKind::Cone, FittedFeature::Cone { apex, d, half_angle }) => {
                n_cone += 1;
                assert!((*half_angle - cone_alpha).abs() <= 1e-11, "cone half_angle err");
                assert!(dot(*d, cone_axis).abs() >= 1.0 - 1e-12, "cone axis mismatch");
                let da = ((apex[0] - cone_apex[0]).powi(2)
                    + (apex[1] - cone_apex[1]).powi(2)
                    + (apex[2] - cone_apex[2]).powi(2))
                .sqrt();
                assert!(da <= 1e-11, "cone apex err {da:e}");
            }
            other => panic!("unexpected kind/feature pair: {other:?}"),
        }
    }
    assert_eq!((n_plane, n_sphere, n_cyl, n_cone), (2, 1, 1, 1));
}

#[test]
fn disconnected_coplanar_pads_split_by_connectivity_radius() {
    let mut pts = Vec::new();
    // Two coplanar datum pads on z = 0 separated by a 40 mm gap.
    pts.extend(gen_plane_grid([0.000, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 0.030, 0.030, 12, 12));
    pts.extend(gen_plane_grid([0.070, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 0.030, 0.030, 12, 12));

    let params = SegmentParams {
        distance_tol: 1e-4,
        max_certified_residual: 2e-4,
        min_segment_points: 50,
        connectivity_radius: Some(0.010),
        ransac_iterations: 400,
        ..SegmentParams::default()
    };
    let report = segment(&pts, None, &params, 7).expect("segment coplanar pads");
    assert_eq!(report.segments.len(), 2, "must split coplanar pads into 2 separate Plane segments");
    assert_eq!(report.unassigned.len(), 0);
    assert!(report.segments.iter().all(|s| s.kind == PrimitiveKind::Plane && s.point_indices.len() == 144));
}

#[test]
fn occam_parsimony_prevents_plane_and_cylinder_overfitting() {
    // 1. Slightly noisy plane with all 4 primitives enabled must certify strictly as Plane.
    let mut plane_pts = gen_plane_grid([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 0.060, 0.060, 16, 16);
    for (i, p) in plane_pts.iter_mut().enumerate() {
        let noise = ((((i as u64).wrapping_mul(2654435761) & 0xff) as f64) / 255.0 - 0.5) * 1.5e-5;
        p[2] += noise;
    }
    let params = SegmentParams {
        distance_tol: 1e-4,
        max_certified_residual: 2e-4,
        min_segment_points: 50,
        ransac_iterations: 600,
        ..SegmentParams::default()
    };
    let plane_rep = segment(&plane_pts, None, &params, 11).expect("segment noisy plane");
    assert_eq!(plane_rep.segments.len(), 1);
    assert_eq!(plane_rep.segments[0].kind, PrimitiveKind::Plane);

    // 2. Slightly noisy cylinder with all 4 primitives (including Cone!) enabled must certify as Cylinder.
    let mut cyl_pts = gen_cylinder([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 0.015, 0.050, 14, 24);
    for (i, p) in cyl_pts.iter_mut().enumerate() {
        let noise = ((((i as u64).wrapping_mul(2246822519) & 0xff) as f64) / 255.0 - 0.5) * 1.5e-5;
        let r = (p[0] * p[0] + p[1] * p[1]).sqrt();
        p[0] += (p[0] / r) * noise;
        p[1] += (p[1] / r) * noise;
    }
    let cyl_rep = segment(&cyl_pts, None, &params, 13).expect("segment noisy cylinder");
    assert_eq!(cyl_rep.segments.len(), 1);
    assert_eq!(cyl_rep.segments[0].kind, PrimitiveKind::Cylinder);
}

#[test]
fn noisy_industrial_scan_with_gross_outliers_leaves_outliers_unassigned() {
    let mut pts = Vec::new();
    let plane_raw = gen_plane_grid([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 0.050, 0.050, 14, 14);
    let cyl_raw = gen_cylinder([0.065, 0.0, 0.030], [0.0, 0.0, 1.0], 0.012, 0.040, 12, 22);
    let sph_raw = gen_sphere([-0.055, 0.025, 0.035], 0.015, 11, 22);

    // Add ±15 µm deterministic measurement noise to every inlier.
    let mut add_noisy = |src: Vec<V3>, offset: u64| {
        for (i, mut p) in src.into_iter().enumerate() {
            for (k, coord) in p.iter_mut().enumerate() {
                let h = ((i as u64 + offset)
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(k as u64 * 1442695040888963407)
                    >> 32)
                    & 0xffff;
                let u = (h as f64) / 65535.0 - 0.5;
                *coord += u * 3.0e-5;
            }
            pts.push(p);
        }
    };
    add_noisy(plane_raw, 1);
    add_noisy(cyl_raw, 1000);
    add_noisy(sph_raw, 2000);
    let n_true_inliers = pts.len();

    // Inject 40 gross stray outliers far from all 3 surfaces.
    for i in 0..40usize {
        let t = (i as f64) * 0.17;
        pts.push([0.12 + 0.04 * t.sin(), -0.09 - 0.03 * t.cos(), 0.09 + 0.002 * (i as f64)]);
    }

    let params = SegmentParams {
        distance_tol: 2.0e-4,
        max_certified_residual: 4.0e-4,
        normal_tol_rad: 18.0 * (PI / 180.0),
        min_segment_points: 60,
        ransac_iterations: 2_000,
        connectivity_radius: Some(0.014),
        ..SegmentParams::default()
    };
    let rep = segment(&pts, None, &params, 99).expect("segment noisy scan");
    assert_eq!(rep.segments.len(), 3, "must recover all 3 primitives under noise + outliers");
    // Every injected outlier (indices >= n_true_inliers) must remain strictly unassigned!
    for outlier_idx in n_true_inliers..pts.len() {
        assert!(
            rep.unassigned.binary_search(&outlier_idx).is_ok(),
            "gross outlier {outlier_idx} was erroneously assigned to a certified segment!"
        );
    }
    // Check certified radii are accurate to within 50 µm.
    for seg in &rep.segments {
        match &seg.fit.feature {
            FittedFeature::Cylinder { r, .. } => assert!((*r - 0.012).abs() <= 5e-5, "cyl r={r}"),
            FittedFeature::Sphere { r, .. } => assert!((*r - 0.015).abs() <= 5e-5, "sph r={r}"),
            FittedFeature::Plane { .. } => {}
            other => panic!("unexpected primitive: {other:?}"),
        }
    }
}

#[test]
fn determinism_and_fail_closed_validation() {
    let pts = gen_sphere([0.01, -0.02, 0.03], 0.020, 10, 18);
    let params = SegmentParams { ransac_iterations: 400, ..SegmentParams::default() };
    let a = segment(&pts, None, &params, 12345).expect("run a");
    let b = segment(&pts, None, &params, 12345).expect("run b");
    assert_eq!(a.digest, b.digest);
    assert_eq!(a, b);

    // Fail-closed error checks.
    assert!(matches!(segment(&[], None, &params, 1), Err(SegmentError::EmptyInput)));
    assert!(matches!(segment(&pts[..5], None, &params, 1), Err(SegmentError::TooFewPoints { .. })));

    let mut bad_nan = pts.clone();
    bad_nan[3][1] = f64::NAN;
    assert!(matches!(segment(&bad_nan, None, &params, 1), Err(SegmentError::NanInput { field: "points" })));

    let mut bad_inf = pts.clone();
    bad_inf[2][0] = f64::INFINITY;
    assert!(matches!(segment(&bad_inf, None, &params, 1), Err(SegmentError::NanInput { field: "points" })));

    let bad_normals = vec![[2.0, 0.0, 0.0]; pts.len()];
    assert!(matches!(
        segment(&pts, Some(&bad_normals), &params, 1),
        Err(SegmentError::InvalidNormals { index: 0, .. })
    ));

    let none_enabled = SegmentParams {
        enabled: EnabledPrimitives { planes: false, spheres: false, cylinders: false, cones: false },
        ..params
    };
    assert!(matches!(segment(&pts, None, &none_enabled, 1), Err(SegmentError::InvalidParams { field: "enabled", .. })));

    let bad_tol = SegmentParams { distance_tol: -1.0, ..params };
    assert!(matches!(segment(&pts, None, &bad_tol, 1), Err(SegmentError::InvalidParams { field: "distance_tol", .. })));

    let mut oob_pts = pts.clone();
    oob_pts[0][0] = 1e200;
    assert!(matches!(segment(&oob_pts, None, &params, 1), Err(SegmentError::OutOfRange { field: "points" })));

    let mut huge_normals = vec![[1.0, 0.0, 0.0]; pts.len()];
    huge_normals[1] = [1e308, 1e308, 1e308];
    assert!(matches!(
        segment(&pts, Some(&huge_normals), &params, 1),
        Err(SegmentError::InvalidNormals { index: 1, .. })
    ));
}

#[test]
fn disconnected_phantom_plane_does_not_mask_connected_sphere() {
    // 10 disconnected small coplanar islands (20 pts each = 200 raw coplanar pts total, separated
    // by 40 mm gaps, each strictly < min_segment_points = 60) alongside one connected 144-pt
    // sphere (r = 16 mm). With connectivity_radius = 12 mm, the phantom plane must NOT beat the
    // sphere or abort segmentation early!
    let mut pts = Vec::new();
    for island in 0..10usize {
        let ox = (island as f64) * 0.050;
        pts.extend(gen_plane_grid([ox, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 0.008, 0.006, 5, 4));
    }
    let sph_c = [0.20, 0.08, 0.04];
    let sph_r = 0.016;
    pts.extend(gen_sphere(sph_c, sph_r, 9, 18)); // 144 pts

    let params = SegmentParams {
        distance_tol: 2e-4,
        max_certified_residual: 4e-4,
        min_segment_points: 60,
        connectivity_radius: Some(0.012),
        ransac_iterations: 1_000,
        ..SegmentParams::default()
    };
    let report = segment(&pts, None, &params, 31).expect("segment with phantom plane");
    assert_eq!(report.segments.len(), 1, "must extract the connected sphere despite 200-pt disconnected plane");
    assert_eq!(report.segments[0].kind, PrimitiveKind::Sphere);
    assert_eq!(report.segments[0].point_indices.len(), 144);
    assert_eq!(report.unassigned.len(), 200);
}

#[test]
fn certifier_enforces_radius_bounds_and_supports_caller_normals() {
    // 1. Valid caller-supplied normals (with slight 5e-5 length drift inside CALLER_NORMAL_TOL)
    //    must be renormalized and certify a sphere cleanly to <= 0.01 pm.
    let sph_c = [0.02, -0.01, 0.03];
    let sph_r = 0.018;
    let pts = gen_sphere(sph_c, sph_r, 10, 18);
    let normals: Vec<V3> = pts
        .iter()
        .map(|p| {
            let u = normalize([p[0] - sph_c[0], p[1] - sph_c[1], p[2] - sph_c[2]]);
            [u[0] * 1.00005, u[1] * 1.00005, u[2] * 1.00005]
        })
        .collect();
    let params = SegmentParams {
        distance_tol: 2e-4,
        max_certified_residual: 4e-4,
        min_segment_points: 40,
        ransac_iterations: 400,
        ..SegmentParams::default()
    };
    let rep = segment(&pts, Some(&normals), &params, 17).expect("segment with caller normals");
    assert_eq!(rep.segments.len(), 1);
    assert_eq!(rep.segments[0].kind, PrimitiveKind::Sphere);
    assert!(rep.segments[0].fit.stats.rms <= 1e-14);

    // 2. Out-of-bounds radius check: build a cylinder of radius 25 mm with a slight 0.05 mm taper
    //    so propose_cone / propose_cylinder can propose near the upper bound, while restricting
    //    max_radius = 0.020 m — certified output MUST never violate max_radius!
    let cyl_pts = gen_cylinder([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 0.025, 0.040, 10, 20);
    let tight_bounds = SegmentParams {
        distance_tol: 2e-4,
        max_certified_residual: 4e-4,
        min_segment_points: 40,
        min_radius: 0.005,
        max_radius: 0.020,
        ransac_iterations: 400,
        enabled: EnabledPrimitives { planes: false, spheres: true, cylinders: true, cones: true },
        ..SegmentParams::default()
    };
    let rep_oob = segment(&cyl_pts, None, &tight_bounds, 23).expect("segment out-of-bounds cylinder");
    assert!(
        rep_oob.segments.is_empty(),
        "no segment with radius 0.025 m may be certified when max_radius = 0.020 m: {:?}",
        rep_oob.segments
    );

    // 3. Explicit certifier bounds_exceeded audit test: noisy cylinder with true radius 20.08 mm
    //    and max_radius = 20.0 mm so RANSAC proposes r <= 20.0 mm, while exact D0 CylinderLs
    //    recovers ~20.08 mm > max_radius and MUST reject into `report.rejected` with `bounds_exceeded`!
    let mut border_cyl = gen_cylinder([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 0.02008, 0.040, 10, 24);
    for (i, p) in border_cyl.iter_mut().enumerate() {
        let jitter = ((((i as u64).wrapping_mul(2654435761) & 0xff) as f64) / 255.0 - 0.5) * 1.6e-4;
        let r = (p[0] * p[0] + p[1] * p[1]).sqrt();
        p[0] += (p[0] / r) * jitter;
        p[1] += (p[1] / r) * jitter;
    }
    let border_params = SegmentParams {
        distance_tol: 3e-4,
        max_certified_residual: 6e-4,
        min_segment_points: 40,
        min_radius: 0.005,
        max_radius: 0.02000,
        ransac_iterations: 400,
        enabled: EnabledPrimitives { planes: false, spheres: false, cylinders: true, cones: false },
        ..SegmentParams::default()
    };
    let rep_border = segment(&border_cyl, None, &border_params, 29).expect("segment boundary cylinder");
    assert!(rep_border.segments.is_empty(), "must refuse to certify cylinder exceeding max_radius");
    assert!(
        rep_border.rejected.iter().any(|r| r.reason == "bounds_exceeded"),
        "expected bounds_exceeded rejection record, got {:?}",
        rep_border.rejected
    );
}
