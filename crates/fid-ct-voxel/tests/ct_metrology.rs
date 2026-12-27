#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_ct_voxel::{
    analyse_porosity, extract_isosurface_mesh, iso50_threshold, measure_mesh_wall_thickness,
    measure_points_wall_thickness, otsu_threshold, refine_surface_point, Connectivity, CtVoxelError, InterpolationMode,
    IsosurfaceOptions, PorosityOptions, SubvoxelConfig, VoxelGrid, WallThicknessOptions,
};
use fid_fit::contract::{Fit, FitParams, FittedFeature, Method, PointsView};
use fid_fit::ls_cyl::CylinderLs;
use fid_fit::ls_rnd::{default_params as rnd_default_params, SphereLs};
use fid_geo_types::FrameRef;

const FRAME: FrameRef = FrameRef::from_bytes([0xC7; 16]);

fn interleaved_xyz(xs: &[f64], ys: &[f64], zs: &[f64]) -> Vec<f64> {
    let mut out = Vec::with_capacity(xs.len() * 3);
    for ((&x, &y), &z) in xs.iter().zip(ys).zip(zs) {
        out.push(x);
        out.push(y);
        out.push(z);
    }
    out
}

#[test]
fn analytical_sphere_phantom_recovers_watertight_mesh_and_sub_nanometre_radius_via_sphere_ls() {
    // Anisotropic CT phantom of a precision ruby calibration sphere (R = 10.000000 mm)
    // centered off-grid at (1.234 mm, -0.567 mm, 0.891 mm).
    // Quadratic attenuation field I(p) = 25500 + 24500 * (R^2 - ||p - c||^2) / R^2:
    // exactly degree-2 polynomial in (x, y, z), so C1 tricubic Catmull-Rom reproduces the
    // isosurface I(p) = 25500 to machine precision (far better than 1 nm!).
    let c_true = [0.001_234, -0.000_567, 0.000_891];
    let r_true = 0.010_000_000; // 10.000000 mm
    let r_sq = r_true * r_true;
    let threshold = 25_500.0;

    let dims = [36, 34, 38];
    let spacing = [0.000_85, 0.000_90, 0.000_80]; // anisotropic voxel pitch (0.80–0.90 mm)
    let origin = [
        c_true[0] - 0.5 * ((dims[0] - 1) as f64) * spacing[0],
        c_true[1] - 0.5 * ((dims[1] - 1) as f64) * spacing[1],
        c_true[2] - 0.5 * ((dims[2] - 1) as f64) * spacing[2],
    ];

    let grid = VoxelGrid::from_fn(FRAME, dims, origin, spacing, None, |p| {
        let dx = p[0] - c_true[0];
        let dy = p[1] - c_true[1];
        let dz = p[2] - c_true[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        threshold + 24_500.0 * ((r_sq - d2) / r_sq)
    })
    .expect("build sphere phantom");

    // 1. Watertight Kuhn 6-tetrahedra extraction + Tricubic Catmull-Rom sub-voxel refinement.
    let res = extract_isosurface_mesh(&grid, threshold, &IsosurfaceOptions::default()).expect("extract sphere mesh");
    let facts = res.mesh.facts();
    assert!(facts.closed, "extracted CT sphere mesh MUST be watertight closed: {facts:?}");
    assert!(facts.oriented, "extracted CT sphere mesh MUST be consistently oriented: {facts:?}");
    assert_eq!(facts.boundary_edges, 0);
    assert_eq!(facts.nonmanifold_edges, 0);
    assert_eq!(facts.misoriented_pairs, 0);
    assert_eq!(facts.degenerate, 0);
    assert_eq!(facts.components, 1);
    assert!(res.mesh.vertex_count() > 2_000);
    assert_eq!(res.unrefined_vertices, 0);

    // 2. Verify every single vertex radial error AND outward triangle normal sign!
    let vb = res.mesh.vertices();
    let mut max_radial_err = 0.0_f64;
    for i in 0..vb.len() {
        let p = vb.point(i).unwrap();
        let r = ((p[0] - c_true[0]).powi(2) + (p[1] - c_true[1]).powi(2) + (p[2] - c_true[2]).powi(2)).sqrt();
        max_radial_err = max_radial_err.max((r - r_true).abs());
    }
    assert!(max_radial_err <= 1e-9, "sphere sub-voxel max radial error {max_radial_err:.3e} m exceeded 1 nm oracle!");

    // Confirm signed volume of the closed mesh is strictly positive (outward normals, not inverted!).
    let mut signed_vol6 = 0.0;
    for tri in res.mesh.triangles() {
        let a = vb.point(tri[0]).unwrap();
        let b = vb.point(tri[1]).unwrap();
        let c = vb.point(tri[2]).unwrap();
        let cx = b[1] * c[2] - b[2] * c[1];
        let cy = b[2] * c[0] - b[0] * c[2];
        let cz = b[0] * c[1] - b[1] * c[0];
        signed_vol6 += a[0] * cx + a[1] * cy + a[2] * cz;
    }
    assert!(signed_vol6 > 0.0, "closed sphere mesh must have positive outward volume, got {signed_vol6}");

    // 3. Certify extracted vertices with deterministic kernel SphereLs (`fid-fit`).
    let xyz = interleaved_xyz(&vb.x, &vb.y, &vb.z);
    let view = PointsView::new(&xyz, None).expect("valid PointsView");
    let fit = SphereLs.fit(&view, &rnd_default_params(), None).expect("SphereLs fit on CT mesh");
    let FittedFeature::Sphere { c, r } = fit.feature else {
        panic!("expected Sphere feature");
    };
    let r_err = (r - r_true).abs();
    let c_err = ((c[0] - c_true[0]).powi(2) + (c[1] - c_true[1]).powi(2) + (c[2] - c_true[2]).powi(2)).sqrt();
    assert!(r_err <= 1e-9, "SphereLs fitted radius error {r_err:.3e} m exceeded 1 nm!");
    assert!(c_err <= 1e-9, "SphereLs fitted center error {c_err:.3e} m exceeded 1 nm!");

    // 4. Verify Tricubic Catmull-Rom strictly beats Trilinear chordal bias by > 1,000x on this curved surface!
    let res_lin = extract_isosurface_mesh(
        &grid,
        threshold,
        &IsosurfaceOptions {
            subvoxel_refinement: true,
            subvoxel: SubvoxelConfig { interpolation: InterpolationMode::Trilinear, ..SubvoxelConfig::default() },
            ..IsosurfaceOptions::default()
        },
    )
    .expect("trilinear sphere");
    let vbl = res_lin.mesh.vertices();
    let mut max_lin_err = 0.0_f64;
    for i in 0..vbl.len() {
        let p = vbl.point(i).unwrap();
        let r = ((p[0] - c_true[0]).powi(2) + (p[1] - c_true[1]).powi(2) + (p[2] - c_true[2]).powi(2)).sqrt();
        max_lin_err = max_lin_err.max((r - r_true).abs());
    }
    assert!(
        max_radial_err * 1_000.0 < max_lin_err,
        "expected tricubic ({max_radial_err:.3e} m) to beat trilinear ({max_lin_err:.3e} m) by > 1000x"
    );
}

#[test]
fn analytical_tilted_cylinder_phantom_recovers_sub_nanometre_radius_via_cylinder_ls() {
    // Precision tilted gauge pin phantom (R = 6.000000 mm, half-length = 12.0 mm, tilted axis)
    // using min(R^2 - rho^2, H^2 - s^2) so the barrel and flat caps are both pure degree-2!
    let axis_raw = [0.22_f64, -0.31, 0.925];
    let axis_len = (axis_raw[0].powi(2) + axis_raw[1].powi(2) + axis_raw[2].powi(2)).sqrt();
    let axis = [axis_raw[0] / axis_len, axis_raw[1] / axis_len, axis_raw[2] / axis_len];
    let c_true = [0.000_35, -0.000_42, 0.000_18];
    let r_true = 0.006_000_000; // 6.000000 mm
    let half_h = 0.012_000_000; // 12.000000 mm
    let r_sq = r_true * r_true;
    let h_sq = half_h * half_h;
    let threshold = 20_000.0;

    let dims = [40, 40, 44];
    let spacing = [0.000_85, 0.000_85, 0.000_85];
    let origin = [
        c_true[0] - 0.5 * ((dims[0] - 1) as f64) * spacing[0],
        c_true[1] - 0.5 * ((dims[1] - 1) as f64) * spacing[1],
        c_true[2] - 0.5 * ((dims[2] - 1) as f64) * spacing[2],
    ];

    let grid = VoxelGrid::from_fn(FRAME, dims, origin, spacing, None, |p| {
        let w = [p[0] - c_true[0], p[1] - c_true[1], p[2] - c_true[2]];
        let s = w[0] * axis[0] + w[1] * axis[1] + w[2] * axis[2];
        let perp_sq = (w[0] - s * axis[0]).powi(2) + (w[1] - s * axis[1]).powi(2) + (w[2] - s * axis[2]).powi(2);
        let f_cyl = (r_sq - perp_sq) / r_sq;
        let f_cap = (h_sq - s * s) / h_sq;
        let f = if f_cyl < f_cap { f_cyl } else { f_cap };
        threshold + 15_000.0 * f
    })
    .expect("build tilted cylinder phantom");

    let res = extract_isosurface_mesh(&grid, threshold, &IsosurfaceOptions::default()).expect("extract cylinder");
    let facts = res.mesh.facts();
    assert!(facts.closed && facts.oriented);
    assert_eq!(facts.boundary_edges, 0);
    assert_eq!(facts.nonmanifold_edges, 0);
    assert_eq!(facts.components, 1);

    // Filter barrel vertices well inside the flat end-caps (|s| <= 7.0 mm, >= 5.0 mm = > 5.8 voxels from cap seam)
    // so every vertex's 4x4x4 Catmull-Rom stencil sits 100% in the quadratic cylindrical barrel branch.
    let vb = res.mesh.vertices();
    let mut bx = Vec::new();
    let mut by = Vec::new();
    let mut bz = Vec::new();
    for i in 0..vb.len() {
        let p = vb.point(i).unwrap();
        let w = [p[0] - c_true[0], p[1] - c_true[1], p[2] - c_true[2]];
        let s = w[0] * axis[0] + w[1] * axis[1] + w[2] * axis[2];
        if s.abs() <= 0.007 {
            bx.push(p[0]);
            by.push(p[1]);
            bz.push(p[2]);
        }
    }
    assert!(bx.len() > 800, "expected dense barrel points, got {}", bx.len());

    let bxyz = interleaved_xyz(&bx, &by, &bz);
    let view = PointsView::new(&bxyz, None).expect("valid PointsView");
    let fit = CylinderLs.fit(&view, &FitParams::new(Method::LeastSquares), Some(1)).expect("CylinderLs fit");
    let FittedFeature::Cylinder { d, r, .. } = fit.feature else {
        panic!("expected Cylinder feature");
    };
    let r_err = (r - r_true).abs();
    let dot_abs = (d[0] * axis[0] + d[1] * axis[1] + d[2] * axis[2]).abs().min(1.0);
    let angle_err = dot_abs.acos();
    assert!(r_err <= 1e-9, "CylinderLs fitted radius error {r_err:.3e} m exceeded 1 nm!");
    assert!(angle_err <= 1e-7, "CylinderLs fitted axis tilt {angle_err:.3e} rad exceeded 1e-7 rad!");
}

#[test]
fn hollow_spherical_shell_wall_thickness_oracle_matches_5mm_within_1nm() {
    // Hollow spherical shell phantom: R_out = 15.000000 mm, R_in = 10.000000 mm -> exact wall = 5.000000 mm!
    // Using f(p) = min(R_out^2 - r^2, r^2 - R_in^2), the switch radius is sqrt((225+100)/2) = 12.748 mm,
    // leaving > 2.25 mm (> 3.7 voxels at h = 0.60 mm) of pure quadratic margin around BOTH walls!
    let c = [0.000_25, -0.000_35, 0.000_15];
    let r_out = 0.015_000_000;
    let r_in = 0.010_000_000;
    let exact_wall = r_out - r_in; // 0.005_000_000 m (5.000000 mm)
    let r_out_sq = r_out * r_out;
    let r_in_sq = r_in * r_in;
    let threshold = 30_000.0;

    let dims = [62, 62, 62];
    let spacing = [0.000_60, 0.000_60, 0.000_60];
    let origin = [
        c[0] - 0.5 * ((dims[0] - 1) as f64) * spacing[0],
        c[1] - 0.5 * ((dims[1] - 1) as f64) * spacing[1],
        c[2] - 0.5 * ((dims[2] - 1) as f64) * spacing[2],
    ];

    let grid = VoxelGrid::from_fn(FRAME, dims, origin, spacing, None, |p| {
        let r2 = (p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) + (p[2] - c[2]).powi(2);
        let f_out = r_out_sq - r2;
        let f_in = r2 - r_in_sq;
        let f = if f_out < f_in { f_out } else { f_in };
        threshold + 1.0e8 * f
    })
    .expect("build hollow shell phantom");

    // 1. Watertight extraction produces TWO closed, oriented concentric spheres (outer + cavity).
    let iso = extract_isosurface_mesh(&grid, threshold, &IsosurfaceOptions::default()).expect("extract shell");
    let facts = iso.mesh.facts();
    assert!(facts.closed && facts.oriented);
    assert_eq!(facts.boundary_edges, 0);
    assert_eq!(facts.nonmanifold_edges, 0);
    assert_eq!(facts.components, 2, "hollow shell must have 2 closed surface components (outer + inner)");

    // 2. Measure wall thickness across ALL outer-shell vertices (and inner-shell vertices -> both equal 5 mm!).
    let report = measure_mesh_wall_thickness(&grid, &iso.mesh, threshold, &WallThicknessOptions::default())
        .expect("wall thickness");
    assert_eq!(report.valid_count, report.sample_count, "every shell vertex must hit the opposite wall");
    assert_eq!(report.unbounded_count, 0);

    let min_err = (report.min_m.unwrap() - exact_wall).abs();
    let max_err = (report.max_m.unwrap() - exact_wall).abs();
    let mean_err = (report.mean_m.unwrap() - exact_wall).abs();
    let p50_err = (report.p50_m.unwrap() - exact_wall).abs();
    assert!(min_err <= 1e-9, "wall min error {min_err:.3e} m exceeded 1 nm!");
    assert!(max_err <= 1e-9, "wall max error {max_err:.3e} m exceeded 1 nm!");
    assert!(mean_err <= 1e-9, "wall mean error {mean_err:.3e} m exceeded 1 nm!");
    assert!(p50_err <= 1e-9, "wall median error {p50_err:.3e} m exceeded 1 nm!");
}

#[test]
fn porosity_separates_exterior_notch_from_dual_internal_spherical_voids() {
    // Solid rectangular block with:
    //  - exterior air margin + an open surface notch connected to the exterior boundary (MUST be excluded!)
    //  - Pore 1 (larger): enclosed sphere at (-3.0 mm, 0.0, 0.0), R = 2.5 mm
    //  - Pore 2 (smaller): enclosed sphere at (+3.5 mm, +1.0 mm, -0.5 mm), R = 1.5 mm
    let dims = [44, 34, 34];
    let spacing = [0.000_5, 0.000_5, 0.000_5]; // 0.5 mm isotropic
    let origin = [-0.011, -0.0085, -0.0085];
    let c1 = [-0.003_0, 0.0, 0.0];
    let r1 = 0.002_5;
    let c2 = [0.003_5, 0.001_0, -0.000_5];
    let r2 = 0.001_5;
    let threshold = 25_000.0;

    let grid = VoxelGrid::from_fn(FRAME, dims, origin, spacing, None, |p| {
        // Outer solid block: [-8.5 mm, +8.5 mm] x [-6 mm, +6 mm] x [-6 mm, +6 mm]
        let in_block = p[0].abs() <= 0.0085 && p[1].abs() <= 0.006 && p[2].abs() <= 0.006;
        if !in_block {
            return 1_000.0;
        }
        // Open exterior notch cutting from +y face down into block (MUST classify as exterior air!).
        if p[0].abs() <= 0.001 && p[1] >= 0.0035 && p[2].abs() <= 0.001 {
            return 1_000.0;
        }
        let d1 = ((p[0] - c1[0]).powi(2) + (p[1] - c1[1]).powi(2) + (p[2] - c1[2]).powi(2)).sqrt();
        if d1 < r1 {
            return 1_000.0 + 4_000.0 * (d1 / r1);
        }
        let d2 = ((p[0] - c2[0]).powi(2) + (p[1] - c2[1]).powi(2) + (p[2] - c2[2]).powi(2)).sqrt();
        if d2 < r2 {
            return 1_000.0 + 4_000.0 * (d2 / r2);
        }
        50_000.0
    })
    .expect("build porosity block");

    let rep6 = analyse_porosity(&grid, threshold, &PorosityOptions::default()).expect("porosity Face6");
    let rep26 =
        analyse_porosity(&grid, threshold, &PorosityOptions { connectivity: Connectivity::Full26, min_voxels: 1 })
            .expect("porosity Full26");

    for rep in [&rep6, &rep26] {
        assert_eq!(rep.pores.len(), 2, "must detect exactly 2 enclosed pores and exclude exterior notch");
        assert_eq!(rep.pores[0].id, 1);
        assert_eq!(rep.pores[1].id, 2);
        assert!(rep.pores[0].voxel_count > rep.pores[1].voxel_count);
        assert_eq!(rep.material_voxels + rep.exterior_air_voxels + rep.void_voxels, grid.len() as u64);

        // Pore 1 (R = 2.5 mm -> D = 5.0 mm) centroid & equivalent diameter within 0.5 voxel.
        let p1 = &rep.pores[0];
        let c1_err = ((p1.centroid_m[0] - c1[0]).powi(2)
            + (p1.centroid_m[1] - c1[1]).powi(2)
            + (p1.centroid_m[2] - c1[2]).powi(2))
        .sqrt();
        assert!(c1_err <= 0.000_25, "pore 1 centroid error {c1_err:.3e} m");
        assert!((p1.equivalent_diameter_m - 2.0 * r1).abs() <= 0.000_35);
        assert!(p1.sphericity > 0.55 && p1.sphericity <= 1.0);

        // Pore 2 (R = 1.5 mm -> D = 3.0 mm) centroid & equivalent diameter within 0.5 voxel.
        let p2 = &rep.pores[1];
        let c2_err = ((p2.centroid_m[0] - c2[0]).powi(2)
            + (p2.centroid_m[1] - c2[1]).powi(2)
            + (p2.centroid_m[2] - c2[2]).powi(2))
        .sqrt();
        assert!(c2_err <= 0.000_25, "pore 2 centroid error {c2_err:.3e} m");
        assert!((p2.equivalent_diameter_m - 2.0 * r2).abs() <= 0.000_35);
        let expected_frac = (rep.void_voxels as f64) / ((rep.material_voxels + rep.void_voxels) as f64);
        assert!((rep.porosity_fraction - expected_frac).abs() < 1e-15);
    }
}

#[test]
fn iso50_and_otsu_recover_bimodal_u16_ct_threshold() {
    // 16-bit CT volume: air peak at 1000, material peak at 50000, linear partial-volume skin -> ISO-50 = 25500!
    let dims = [28, 28, 28];
    let spacing = [0.001, 0.001, 0.001];
    let origin = [-0.0135, -0.0135, -0.0135];
    let mut raw = Vec::with_capacity(dims[0] * dims[1] * dims[2]);
    for z in 0..dims[2] {
        let pz = origin[2] + (z as f64) * spacing[2];
        for y in 0..dims[1] {
            let py = origin[1] + (y as f64) * spacing[1];
            for x in 0..dims[0] {
                let px = origin[0] + (x as f64) * spacing[0];
                let r = (px * px + py * py + pz * pz).sqrt();
                let t = ((0.0085 - r) / 0.0015 + 0.5).clamp(0.0, 1.0);
                let intensity = (1_000.0 + 49_000.0 * t).round() as u16;
                raw.push(intensity);
            }
        }
    }
    let grid = VoxelGrid::from_u16(FRAME, dims, origin, spacing, &raw, None).expect("from_u16");
    let iso = iso50_threshold(&grid).expect("iso50");
    let otsu = otsu_threshold(&grid, 256).expect("otsu");
    assert_eq!(iso.otsu_threshold, otsu);
    assert!((iso.air_mode - 1_000.0).abs() <= 250.0, "air mode {}", iso.air_mode);
    assert!((iso.material_mode - 50_000.0).abs() <= 250.0, "material mode {}", iso.material_mode);
    assert!((iso.threshold - 25_500.0).abs() <= 250.0, "ISO-50 threshold {}", iso.threshold);
}

#[test]
fn d0_determinism_signed_zero_canonicalization_and_fail_closed_hostile_inputs() {
    // 1. Canonical digest treats -0.0 and +0.0 identically, and all pipeline digests repeat bit-for-bit.
    let g_pos = VoxelGrid::new(FRAME, [2, 2, 2], [0.0, 0.0, 0.0], [0.001, 0.001, 0.001], vec![0.0; 8], None).unwrap();
    let g_neg =
        VoxelGrid::new(FRAME, [2, 2, 2], [-0.0, -0.0, -0.0], [0.001, 0.001, 0.001], vec![-0.0; 8], None).unwrap();
    assert_eq!(g_pos.canonical_digest(), g_neg.canonical_digest());

    // Constant volume refuses bimodal thresholding (DegenerateHistogram).
    let deg = iso50_threshold(&g_pos).expect_err("constant volume must fail");
    assert_eq!(deg.code(), "ct.degenerate_histogram");

    // Hostile dimension, budget, length, spacing, NaN/Inf, and parameter errors all fail closed!
    assert_eq!(
        VoxelGrid::new(FRAME, [1, 4, 4], [0.0; 3], [0.001; 3], vec![0.0; 16], None).unwrap_err().code(),
        "ct.invalid_dimensions"
    );
    assert_eq!(
        VoxelGrid::new(FRAME, [4, 4, 4], [0.0; 3], [0.001; 3], vec![0.0; 64], Some(32)).unwrap_err().code(),
        "ct.budget_exceeded"
    );
    assert_eq!(
        VoxelGrid::new(FRAME, [2, 2, 2], [0.0; 3], [0.001; 3], vec![0.0; 7], None).unwrap_err().code(),
        "ct.length_mismatch"
    );
    assert_eq!(
        VoxelGrid::new(FRAME, [2, 2, 2], [0.0; 3], [0.0, 0.001, 0.001], vec![0.0; 8], None).unwrap_err().code(),
        "ct.invalid_spacing"
    );
    assert_eq!(
        VoxelGrid::new(FRAME, [2, 2, 2], [f64::NAN, 0.0, 0.0], [0.001; 3], vec![0.0; 8], None).unwrap_err().code(),
        "ct.non_finite_input"
    );
    let mut with_nan = vec![1.0; 8];
    with_nan[5] = f64::INFINITY;
    assert_eq!(
        VoxelGrid::new(FRAME, [2, 2, 2], [0.0; 3], [0.001; 3], with_nan, None).unwrap_err().code(),
        "ct.non_finite_input"
    );
    assert_eq!(
        VoxelGrid::from_f32(FRAME, [2, 2, 2], [0.0; 3], [0.001; 3], &[f32::NAN; 8], None).unwrap_err().code(),
        "ct.non_finite_input"
    );
    assert_eq!(
        extract_isosurface_mesh(&g_pos, f64::NAN, &IsosurfaceOptions::default()).unwrap_err().code(),
        "ct.invalid_threshold"
    );
    assert_eq!(
        refine_surface_point(&g_pos, [f64::NAN, 0.0, 0.0], 0.5, &SubvoxelConfig::default()).unwrap_err().code(),
        "ct.non_finite_input"
    );
    assert_eq!(
        measure_points_wall_thickness(&g_pos, &[[0.0, 0.0, 0.0]], f64::INFINITY, &WallThicknessOptions::default())
            .unwrap_err()
            .code(),
        "ct.invalid_threshold"
    );
    assert_eq!(
        analyse_porosity(&g_pos, 0.5, &PorosityOptions { connectivity: Connectivity::Face6, min_voxels: 0 })
            .unwrap_err()
            .code(),
        "ct.invalid_parameter"
    );

    // Budget enforcement on mesh vertex limit.
    let small = VoxelGrid::from_fn(FRAME, [10, 10, 10], [-0.0045; 3], [0.001; 3], None, |p| {
        let r = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
        0.003 - r
    })
    .unwrap();
    let err =
        extract_isosurface_mesh(&small, 0.0, &IsosurfaceOptions { max_vertices: 10, ..IsosurfaceOptions::default() })
            .unwrap_err();
    assert!(matches!(err, CtVoxelError::BudgetExceeded { limit: 10, .. }));

    // Bit-identical D0 repeatability across two runs.
    let run1 = extract_isosurface_mesh(&small, 0.0, &IsosurfaceOptions::default()).unwrap();
    let run2 = extract_isosurface_mesh(&small, 0.0, &IsosurfaceOptions::default()).unwrap();
    assert_eq!(run1.mesh_digest, run2.mesh_digest);
    let w1 = measure_mesh_wall_thickness(&small, &run1.mesh, 0.0, &WallThicknessOptions::default()).unwrap();
    let w2 = measure_mesh_wall_thickness(&small, &run2.mesh, 0.0, &WallThicknessOptions::default()).unwrap();
    assert_eq!(w1.digest, w2.digest);
    let p1 = analyse_porosity(&small, 0.0, &PorosityOptions::default()).unwrap();
    let p2 = analyse_porosity(&small, 0.0, &PorosityOptions::default()).unwrap();
    assert_eq!(p1.digest, p2.digest);
}

#[test]
fn wall_thickness_respects_short_max_distance_exact_s_start_and_step_budget() {
    let spacing = [0.001, 0.001, 0.001]; // h = 1.0 mm, default s_start = 0.25 mm
    let dims = [12, 8, 8];
    let origin = [-0.004, -0.0035, -0.0035];
    let make_slab = |thickness_m: f64| {
        VoxelGrid::from_fn(FRAME, dims, origin, spacing, None, |p| thickness_m * p[0] - p[0] * p[0]).unwrap()
    };

    // Case A: wall thickness equals exact s_start (0.25 mm) -> fa == 0.0 hit at s_start!
    let slab_exact = make_slab(0.000_25);
    let rep_exact =
        measure_points_wall_thickness(&slab_exact, &[[0.0, 0.0, 0.0]], 0.0, &WallThicknessOptions::default())
            .expect("exact s_start hit");
    assert_eq!(rep_exact.valid_count, 1);
    let t_exact = rep_exact.per_vertex_thickness_m[0].expect("must detect exact s_start root");
    assert!((t_exact - 0.000_25).abs() <= 1e-12, "exact s_start error: {t_exact}");

    // Case B: max_distance_m (0.10 mm) < s_start (0.25 mm) on 3.0 mm slab -> MUST return None (unbounded)!
    let slab_thick = make_slab(0.003);
    let opts_short = WallThicknessOptions { max_distance_m: Some(0.000_10), ..WallThicknessOptions::default() };
    let rep_short =
        measure_points_wall_thickness(&slab_thick, &[[0.0, 0.0, 0.0]], 0.0, &opts_short).expect("short max_distance");
    assert_eq!(rep_short.valid_count, 0);
    assert_eq!(rep_short.unbounded_count, 1);
    assert_eq!(rep_short.per_vertex_thickness_m, vec![None]);

    // Case C: max_distance_m (0.20 mm) < s_start (0.25 mm) on 0.15 mm thin wall -> bracket [0.10, 0.20] recovers 0.15 mm!
    let slab_thin = make_slab(0.000_15);
    let opts_thin = WallThicknessOptions { max_distance_m: Some(0.000_20), ..WallThicknessOptions::default() };
    let rep_thin = measure_points_wall_thickness(&slab_thin, &[[0.0, 0.0, 0.0]], 0.0, &opts_thin)
        .expect("thin wall within capped probe");
    assert_eq!(rep_thin.valid_count, 1);
    let t_thin = rep_thin.per_vertex_thickness_m[0].expect("must recover thin wall <= max_distance_m");
    assert!(t_thin <= 0.000_20);
    assert!((t_thin - 0.000_15).abs() <= 1e-12, "thin wall error: {t_thin}");

    // Case D: ray step count exceeding MAX_RAY_STEPS fails closed with BudgetExceeded instead of silently returning None.
    let opts_huge = WallThicknessOptions { max_distance_m: Some(1_000.0), ..WallThicknessOptions::default() };
    let err = measure_points_wall_thickness(&slab_thick, &[[0.0, 0.0, 0.0]], 0.0, &opts_huge).unwrap_err();
    assert_eq!(err.code(), "ct.budget_exceeded");
}

#[test]
fn iso50_and_otsu_handle_large_offset_large_scale_and_subnormal_spans() {
    let make_bimodal = |lo: f64, hi: f64| {
        let mut vals = Vec::with_capacity(64);
        for i in 0..64 {
            vals.push(if i < 32 { lo } else { hi });
        }
        VoxelGrid::new(FRAME, [4, 4, 4], [0.0; 3], [0.001; 3], vals, None).unwrap()
    };

    // 1. Large world offset (1e14 + [0, 1]) — zero cancellation!
    let g_off = make_bimodal(1.0e14, 1.0e14 + 1.0);
    let r_off = iso50_threshold(&g_off).expect("large-offset iso50");
    assert!(r_off.threshold.is_finite() && r_off.otsu_threshold.is_finite());
    assert!((r_off.threshold - (1.0e14 + 0.5)).abs() <= 0.05, "offset threshold: {}", r_off.threshold);

    // 2. Large intensity scale ([0, 1e200]) — zero between-class variance overflow!
    let g_big = make_bimodal(0.0, 1.0e200);
    let r_big = iso50_threshold(&g_big).expect("large-scale iso50");
    assert!(r_big.threshold.is_finite() && r_big.otsu_threshold.is_finite());
    assert!(r_big.otsu_threshold > 0.0 && r_big.otsu_threshold < 1.0e200);
    assert!((r_big.threshold - 5.0e199).abs() <= 1.0e198, "big threshold: {:e}", r_big.threshold);

    // 3. Subnormal intensity span ([0, 1e-310]) — zero 1/span overflow or NaN!
    let g_sub = make_bimodal(0.0, 1.0e-310);
    let r_sub = iso50_threshold(&g_sub).expect("subnormal-span iso50");
    assert!(r_sub.threshold.is_finite() && r_sub.otsu_threshold.is_finite());
    assert!(r_sub.otsu_threshold > 0.0 && r_sub.otsu_threshold < 1.0e-310);
    assert!((r_sub.threshold - 5.0e-311).abs() <= 1.0e-312, "subnormal threshold: {:e}", r_sub.threshold);
}

#[test]
fn porosity_distinguishes_face6_vs_full26_across_diagonal_air_bridge() {
    let dims = [7, 7, 7];
    let mut vals = vec![50_000.0; 7 * 7 * 7];
    for k in 0..4usize {
        let idx = k + dims[0] * (k + dims[1] * k);
        vals[idx] = 1_000.0;
    }
    let grid = VoxelGrid::new(FRAME, dims, [0.0; 3], [0.001; 3], vals, None).unwrap();

    // Under Face6, only (0,0,0) touches the outer boundary; (1,1,1), (2,2,2), (3,3,3) are 3 enclosed pores.
    let rep6 = analyse_porosity(&grid, 25_000.0, &PorosityOptions { connectivity: Connectivity::Face6, min_voxels: 1 })
        .expect("Face6 diagonal bridge");
    assert_eq!(rep6.exterior_air_voxels, 1);
    assert_eq!(rep6.void_voxels, 3);
    assert_eq!(rep6.pores.len(), 3);

    // Under Full26, the diagonal chain links all 4 voxels directly to the exterior boundary.
    let rep26 =
        analyse_porosity(&grid, 25_000.0, &PorosityOptions { connectivity: Connectivity::Full26, min_voxels: 1 })
            .expect("Full26 diagonal bridge");
    assert_eq!(rep26.exterior_air_voxels, 4);
    assert_eq!(rep26.void_voxels, 0);
    assert!(rep26.pores.is_empty());
}

#[test]
fn refine_surface_point_syncs_residual_at_max_iters_one_and_rejects_overflow_spacing() {
    // Astronomical spacing overflowing voxel volume must fail closed on construction.
    assert_eq!(
        VoxelGrid::new(FRAME, [2, 2, 2], [0.0; 3], [1.0e150; 3], vec![0.0; 8], None).unwrap_err().code(),
        "ct.invalid_spacing"
    );

    // Single-iteration refinement must return a residual matching the field at the returned position_m.
    let r_true = 0.005;
    let grid = VoxelGrid::from_fn(FRAME, [20, 20, 20], [-0.0095; 3], [0.001; 3], None, |p| {
        let r2 = p[0] * p[0] + p[1] * p[1] + p[2] * p[2];
        10_000.0 * (r_true * r_true - r2) / (r_true * r_true)
    })
    .unwrap();
    let cfg = SubvoxelConfig { max_iters: 1, ..SubvoxelConfig::default() };
    let refined = refine_surface_point(&grid, [r_true + 0.000_35, 0.0, 0.0], 0.0, &cfg)
        .expect("refine 1 iter")
        .expect("must bracket crossing");
    let sampled = grid.sample(refined.position_m, InterpolationMode::TricubicCatmullRom).expect("in bounds");
    assert!(
        (refined.residual - sampled).abs() <= 1e-12,
        "residual {} drifted from sampled value {} at returned position_m",
        refined.residual,
        sampled
    );
}

#[test]
fn porosity_digest_distinguishes_spacing_and_rejects_total_volume_or_area_overflow() {
    // 1. Two zero-pore solid grids differing ONLY in voxel pitch MUST produce distinct PorosityReport digests!
    let g1 = VoxelGrid::new(FRAME, [4, 4, 4], [0.0; 3], [0.001; 3], vec![50_000.0; 64], None).unwrap();
    let g2 = VoxelGrid::new(FRAME, [4, 4, 4], [0.0; 3], [0.002; 3], vec![50_000.0; 64], None).unwrap();
    let r1 = analyse_porosity(&g1, 25_000.0, &PorosityOptions::default()).unwrap();
    let r2 = analyse_porosity(&g2, 25_000.0, &PorosityOptions::default()).unwrap();
    assert!(r1.pores.is_empty() && r2.pores.is_empty());
    assert_ne!(r1.material_volume_m3, r2.material_volume_m3);
    assert_ne!(r1.digest, r2.digest, "PorosityReport digest must commit to physical material_volume_m3");

    // 2. Total-grid volume overflow (1000 * (1e102)^3 = 1e309 -> inf) fails closed on construction.
    assert_eq!(
        VoxelGrid::new(FRAME, [10, 10, 10], [0.0; 3], [1.0e102; 3], vec![50_000.0; 1000], None).unwrap_err().code(),
        "ct.invalid_spacing"
    );

    // 3. Exposed multi-face surface area overflow (area_xy = 1e308 is finite, 2 * 27 * area_xy -> inf) fails closed.
    assert_eq!(
        VoxelGrid::new(FRAME, [3, 3, 3], [0.0; 3], [1.0e154, 1.0e154, 1.0e-100], vec![50_000.0; 27], None)
            .unwrap_err()
            .code(),
        "ct.invalid_spacing"
    );
}

#[test]
fn extreme_ieee754_boundaries_fail_closed_without_inf_or_spurious_zero() {
    // 1. Shifted centroid at f64::MAX origin with tiny deficit weight stays exact & finite (no +inf escape!).
    let dims = [3, 3, 7];
    let mut vals = vec![1.0; 63];
    for z in 1..=5usize {
        vals[1 + 3 * (1 + 3 * z)] = 0.0;
    }
    let g_max = VoxelGrid::new(FRAME, dims, [f64::MAX, 0.0, 0.0], [1.0, 1.0, 1.0], vals, None).unwrap();
    let rep = analyse_porosity(&g_max, 5.0e-300, &PorosityOptions::default()).expect("shifted porosity");
    assert_eq!(rep.pores.len(), 1);
    let c = rep.pores[0].centroid_m;
    assert!(c[0].is_finite() && c[1].is_finite() && c[2].is_finite(), "centroid must be finite: {c:?}");
    assert_eq!(c[0], f64::MAX);
    assert!((c[1] - 1.0).abs() <= 1e-12);
    assert!((c[2] - 3.0).abs() <= 1e-12);

    // 2. Extreme-span +-1.5e308 ramp in refine_surface_point never escapes a non-finite residual.
    let ramp = [
        -1.5e308, -1.0e308, -0.9e308, -0.8e308, -0.7e308, -0.6e308, -0.5e308, -0.45e308, -0.4e308, -0.35e308, 0.3e308,
        1.0e308, 1.7e308,
    ];
    let mut rvals = Vec::with_capacity(13 * 2 * 2);
    for _z in 0..2 {
        for _y in 0..2 {
            rvals.extend_from_slice(&ramp);
        }
    }
    let g_ramp = VoxelGrid::new(FRAME, [13, 2, 2], [0.0; 3], [1.0; 3], rvals, None).unwrap();
    let cfg = SubvoxelConfig {
        interpolation: InterpolationMode::Trilinear,
        search_half_voxels: 11.4,
        bracket_steps: 1,
        max_iters: 1,
        pos_tol_voxels: 1e-13,
    };
    let r_out = refine_surface_point(&g_ramp, [0.5, 0.5, 0.5], 1.5e308, &cfg);
    assert!(
        matches!(r_out, Err(CtVoxelError::NonFiniteInput { .. }) | Ok(None)),
        "expected fail-closed non-finite or unbracketed, got {r_out:?}"
    );

    // 3. Subnormal spacing (5e-324 m) underflowing s_start/ds/step fails closed instead of returning 0.0 m.
    let mut sub_vals = vec![0.0; 8];
    for z in 0..2usize {
        for y in 0..2usize {
            for x in 0..2usize {
                sub_vals[x + 2 * (y + 2 * z)] = (y as f64) * 10.0;
            }
        }
    }
    let g_sub = VoxelGrid::new(FRAME, [2, 2, 2], [0.0; 3], [f64::from_bits(1), 1.0, 1.0], sub_vals, None).unwrap();
    let w_err =
        measure_points_wall_thickness(&g_sub, &[[0.0, 0.5, 0.5]], 5.0, &WallThicknessOptions::default()).unwrap_err();
    assert_eq!(w_err.code(), "ct.invalid_parameter");
    let s_err = refine_surface_point(&g_sub, [0.0, 0.4, 0.5], 5.0, &SubvoxelConfig::default()).unwrap_err();
    assert_eq!(s_err.code(), "ct.invalid_parameter");
}
