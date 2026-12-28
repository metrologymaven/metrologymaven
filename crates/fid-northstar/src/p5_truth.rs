//! Pillar P5: Metrology Truth & Cross-Platform Determinism Oracle (D-056, `PLAT.HW.SUITE.NSTAR`).
//!
//! Verifies sub-picometre accuracy of `fid-fit` across **all** generated points on exact
//! non-axis-aligned tilted 3D geometries (enforcing finite unit vectors, normal/axis tilt,
//! axis offset, radius, and max point-to-surface residual) plus multi-run bit-exact `D0`
//! SHA-256 package & journal determinism on `fid-slice`.

use std::sync::atomic::AtomicBool;

use fid_align_solve::{
    bestfit, solve_321_elements, validate as validate_align_constraints, BestfitParams, DofLocks, FrameContext,
    LockFrameRef, Metric as AlignMetric, Reference as AlignReference, Rps321Tolerances, RpsElement,
    Scope as AlignScope, SignedAxis, StopCriteria, Threshold as AlignThreshold, WeightSpec,
};
use fid_canon::digest_bytes;
use fid_fit::contract::{Fit, FitParams, FittedFeature, Method, PointsView};
use fid_fit::ls_cyl::fit_cylinder;
use fid_fit::ls_lin::PlaneLs;
use fid_geo_dist::{MeshTarget, SignTarget};
use fid_geo_frame::{FrameId, FrameTree, Rigid, Transform};
use fid_geo_types::PointSet;
use fid_gps::form::{evaluate_form, FormElement, KrnFitProvider};
use fid_gps::zone::shape::{ZoneInput, ZoneShape};
use fid_slice::{demo_job, run_slice};

use crate::p1_speed::{
    build_gauge_block_icp_fixture, build_mz_circle_chain, build_tilted_zone_pose, mat3_to_bits, point_to_line_distance,
    quat_rotation, rotation_angle_err_rad, synth_mz_circle_points, synth_tilted_cylinder, synth_tilted_plane,
    synth_zone_cylinder, synth_zone_offset, synth_zone_sphere, synth_zone_two_planes, vec3_to_bits,
    verified_axis_angle_rad, verify_form_mz_circle, verify_icp_output, verify_zone_contains_boundary, CYL_ORIGIN_M,
    PLANE_ORIGIN_M, ZONE_DRIVING_PRIMARY,
};
use crate::targets::{round4, NorthStarError, RawMetric};

const METRES_TO_PICOMETRES: f64 = 1e12;

/// Runs Pillar P5 analytical metrology truth and multi-run D0 determinism checks.
pub fn run_p5_truth() -> Result<Vec<RawMetric>, NorthStarError> {
    let mut metrics = Vec::new();
    let params = FitParams::new(Method::LeastSquares);

    // 1. Exact tilted 3D plane (4,096 points): enforce finite unit normal, tilt bound, origin distance,
    //    and max orthogonal point-to-plane residual across all 4,096 points.
    let (plane_pts, true_n) = synth_tilted_plane(4096, 0x05A1_E001);
    let plane_view = PointsView::new(&plane_pts, None)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("plane oracle view failed: {e}")))?;
    let plane_res = PlaneLs
        .fit(&plane_view, &params, None)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("plane oracle fit failed: {e}")))?;
    let (plane_max_err_pm, plane_normal_err) = match plane_res.feature {
        FittedFeature::Plane { p, n } => {
            if !p.iter().all(|v| v.is_finite()) {
                return Err(NorthStarError::new("NS-ANTI-GAME", "PlaneLs returned non-finite anchor"));
            }
            let normal_err = verified_axis_angle_rad(n, true_n, "P5 plane normal")?;
            if normal_err > 1e-11 {
                return Err(NorthStarError::new(
                    "NS-ORACLE",
                    format!("P5 plane normal tilt {normal_err:.3e} rad exceeds 1e-11 rad"),
                ));
            }
            let mut max_dist_m = ((PLANE_ORIGIN_M[0] - p[0]) * n[0]
                + (PLANE_ORIGIN_M[1] - p[1]) * n[1]
                + (PLANE_ORIGIN_M[2] - p[2]) * n[2])
                .abs();
            for chunk in plane_pts.as_chunks::<3>().0 {
                let d = ((chunk[0] - p[0]) * n[0] + (chunk[1] - p[1]) * n[1] + (chunk[2] - p[2]) * n[2]).abs();
                if !d.is_finite() {
                    return Err(NorthStarError::new("NS-ANTI-GAME", "non-finite point-to-plane residual"));
                }
                if d > max_dist_m {
                    max_dist_m = d;
                }
            }
            (max_dist_m * METRES_TO_PICOMETRES, normal_err)
        }
        _ => return Err(NorthStarError::new("NS-ORACLE", "expected Plane from PlaneLs")),
    };
    metrics.push(RawMetric {
        id: "p5.oracle.plane_exact_err_pm".to_owned(),
        value: round4(plane_max_err_pm),
        unit: "pm".to_owned(),
        digest: digest_bytes(format!("p5-plane:{plane_max_err_pm:.6e}:{plane_normal_err:.6e}").as_bytes()).to_string(),
        detail: format!(
            "4096 tilted pts; max_residual={plane_max_err_pm:.4} pm, normal_err={plane_normal_err:.2e} rad"
        ),
    });

    // 2. Exact tilted 3D cylinder (2,048 points, R=12.5 mm): enforce finite unit axis, axis tilt,
    //    centerline offset, radius error, and max orthogonal point-to-cylinder residual across all points.
    let true_r = 0.0125_f64;
    let (cyl_pts, true_axis) = synth_tilted_cylinder(2048, true_r, 0x05C1_0002);
    let cyl_view = PointsView::new(&cyl_pts, None)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("cylinder oracle view failed: {e}")))?;
    let cyl_fit = fit_cylinder(&cyl_view, &params, Some(7))
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("cylinder oracle fit failed: {e}")))?;
    let (cyl_max_err_pm, cyl_r_err_pm, cyl_axis_err) = match cyl_fit.result.feature {
        FittedFeature::Cylinder { p, d, r } => {
            if !p.iter().all(|v| v.is_finite()) || !r.is_finite() {
                return Err(NorthStarError::new("NS-ANTI-GAME", "fit_cylinder returned non-finite parameters"));
            }
            let axis_err = verified_axis_angle_rad(d, true_axis, "P5 cylinder axis")?;
            let axis_offset = point_to_line_distance(CYL_ORIGIN_M, p, d);
            if !axis_offset.is_finite() || axis_err > 1e-10 || axis_offset > 1e-10 {
                return Err(NorthStarError::new(
                    "NS-ORACLE",
                    format!("P5 cylinder axis error={axis_err:.3e} rad, offset={axis_offset:.3e} m"),
                ));
            }
            let r_err = (r - true_r).abs();
            let mut max_err_m = r_err.max(axis_offset);
            for chunk in cyl_pts.as_chunks::<3>().0 {
                let radial = point_to_line_distance([chunk[0], chunk[1], chunk[2]], p, d);
                let res = (radial - r).abs();
                if !res.is_finite() {
                    return Err(NorthStarError::new("NS-ANTI-GAME", "non-finite point-to-cylinder residual"));
                }
                if res > max_err_m {
                    max_err_m = res;
                }
            }
            (max_err_m * METRES_TO_PICOMETRES, r_err * METRES_TO_PICOMETRES, axis_err)
        }
        _ => return Err(NorthStarError::new("NS-ORACLE", "expected Cylinder from fit_cylinder")),
    };
    metrics.push(RawMetric {
        id: "p5.oracle.cylinder_exact_err_pm".to_owned(),
        value: round4(cyl_max_err_pm),
        unit: "pm".to_owned(),
        digest: digest_bytes(format!("p5-cyl:{cyl_max_err_pm:.6e}:{cyl_axis_err:.6e}").as_bytes()).to_string(),
        detail: format!(
            "2048 tilted pts; max_err={cyl_max_err_pm:.4} pm (r_err={cyl_r_err_pm:.4} pm), axis_err={cyl_axis_err:.2e} rad"
        ),
    });

    // 3. Multi-run D0 bit-exact SHA-256 package + journal determinism across 5 runs.
    let job = demo_job();
    let first = run_slice(&job).map_err(|e| NorthStarError::new("NS-ORACLE", format!("D0 run 0 failed: {e}")))?;
    let mut mismatches = 0usize;
    for rep in 1..5usize {
        let next =
            run_slice(&job).map_err(|e| NorthStarError::new("NS-ORACLE", format!("D0 run {rep} failed: {e}")))?;
        if next.package_digest != first.package_digest
            || next.journal_head != first.journal_head
            || next.package_bytes != first.package_bytes
        {
            mismatches += 1;
        }
    }
    metrics.push(RawMetric {
        id: "p5.determinism.d0_mismatch_count".to_owned(),
        value: mismatches as f64,
        unit: "count".to_owned(),
        digest: first.package_digest.to_string(),
        detail: format!("5 consecutive fid-slice runs verified byte-identical ({} mismatches)", mismatches),
    });

    // 4. Exact tilted SE(3) gauge-block PointToPlane ICP analytical oracle (240 pts, 2-run D0).
    metrics.push(run_p5_align_icp_oracle()?);

    // 5. Exact tilted non-orthogonal 3-2-1 datum alignment analytical oracle (Gram-Schmidt, 2-run D0).
    metrics.push(run_p5_align_321_oracle()?);

    // 6. Exact off-origin Voronoi Minimum-Zone Circularity oracle (256 pts, 2-run D0).
    metrics.push(run_p5_gdt_roundness_mz_oracle()?);

    // 7. Exact tilted 3D tolerance-zone sizing oracle across TwoPlanes, Cylinder, Sphere & Offset (4096 pts/shape, 2-run D0).
    metrics.push(run_p5_gdt_zone_oracle()?);

    Ok(metrics)
}

fn run_p5_align_icp_oracle() -> Result<RawMetric, NorthStarError> {
    let fx = build_gauge_block_icp_fixture(40, 0x05A1_0240)?;
    let n_pts = fx.measured_pts.len();
    let mesh_target = MeshTarget::new(&fx.mesh, &fx.bvh)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("P5 ICP MeshTarget failed: {e}")))?;
    let sign_target = SignTarget::new(mesh_target)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("P5 ICP SignTarget failed: {e}")))?;
    let ps = PointSet::from_points(fx.frame, &fx.measured_pts)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("P5 ICP PointSet failed: {e}")))?;
    let tree = FrameTree::new();
    let fctx = FrameContext { tree: &tree, parent: FrameId::WORLD };
    let cs = validate_align_constraints(
        DofLocks::NONE,
        LockFrameRef::Parent,
        &fctx,
        &Rigid::IDENTITY,
        &WeightSpec::default(),
        n_pts,
    )
    .map_err(|e| NorthStarError::new("NS-ORACLE", format!("P5 ICP constraints failed: {e}")))?;
    let stop = StopCriteria {
        max_iterations: 50,
        translation_tol: 1e-14,
        rotation_tol: 1e-14,
        objective_rel_tol: 1e-12,
        divergence_window: 5,
    };
    let params = BestfitParams {
        frame: fx.frame,
        scope: AlignScope::GLOBAL,
        metric: AlignMetric::PointToPlane,
        constraints: &cs,
        outlier: None,
        stop,
        max_corr_distance: None,
        threads: 1,
        cond_threshold: AlignThreshold::DEFAULT,
    };
    let cancel = AtomicBool::new(false);

    let run0 = bestfit(&ps, AlignReference::Mesh(&sign_target), &params, &cancel)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("P5 ICP run 0 failed: {e}")))?;
    let run1 = bestfit(&ps, AlignReference::Mesh(&sign_target), &params, &cancel)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("P5 ICP run 1 failed: {e}")))?;

    let (max_err_m, theta_err_rad, dt_m) = verify_icp_output(&run0, &fx)?;
    let _ = verify_icp_output(&run1, &fx)?;

    let p0 =
        run0.final_pose().ok_or_else(|| NorthStarError::new("NS-ANTI-GAME", "P5 ICP run 0 missing final_pose"))?.pose();
    let p1 =
        run1.final_pose().ok_or_else(|| NorthStarError::new("NS-ANTI-GAME", "P5 ICP run 1 missing final_pose"))?.pose();
    let digest0 = run0.report().digest();
    let digest1 = run1.report().digest();
    if digest0 != digest1
        || mat3_to_bits(&p0.r()) != mat3_to_bits(&p1.r())
        || vec3_to_bits(&p0.t()) != vec3_to_bits(&p1.t())
    {
        return Err(NorthStarError::new("NS-ANTI-GAME", "P5 ICP 2-run D0 digest/pose mismatch"));
    }

    let err_pm = max_err_m * METRES_TO_PICOMETRES;
    Ok(RawMetric {
        id: "p5.oracle.align_icp_exact_err_pm".to_owned(),
        value: round4(err_pm),
        unit: "pm".to_owned(),
        digest: digest0.to_string(),
        detail: format!(
            "{n_pts} pts SE(3) ICP; max_err={err_pm:.4} pm (dt={:.4} pm), rot_err={theta_err_rad:.2e} rad, 2-run D0",
            dt_m * METRES_TO_PICOMETRES
        ),
    })
}

fn run_p5_align_321_oracle() -> Result<RawMetric, NorthStarError> {
    let r_true = quat_rotation([5.0, 1.0, -2.0, 3.0]);
    let o_w = [0.1875_f64, -0.125_f64, 0.25_f64];
    let t_true = [
        -(r_true[0][0] * o_w[0] + r_true[0][1] * o_w[1] + r_true[0][2] * o_w[2]),
        -(r_true[1][0] * o_w[0] + r_true[1][1] * o_w[1] + r_true[1][2] * o_w[2]),
        -(r_true[2][0] * o_w[0] + r_true[2][1] * o_w[1] + r_true[2][2] * o_w[2]),
    ];

    // Primary plane normal = +Z part axis = row 2 of R_true; point lies on z_part = 0 plane.
    let p1 = [
        o_w[0] + 0.05 * r_true[0][0] - 0.03 * r_true[1][0],
        o_w[1] + 0.05 * r_true[0][1] - 0.03 * r_true[1][1],
        o_w[2] + 0.05 * r_true[0][2] - 0.03 * r_true[1][2],
    ];
    let primary = RpsElement::Plane { point: p1, normal: r_true[2] };

    // Secondary line direction intentionally tilted +0.25 along +Z to exercise Gram-Schmidt projection.
    let raw_d2 =
        [r_true[0][0] + 0.25 * r_true[2][0], r_true[0][1] + 0.25 * r_true[2][1], r_true[0][2] + 0.25 * r_true[2][2]];
    let d2_len = (raw_d2[0] * raw_d2[0] + raw_d2[1] * raw_d2[1] + raw_d2[2] * raw_d2[2]).sqrt();
    let d2 = [raw_d2[0] / d2_len, raw_d2[1] / d2_len, raw_d2[2] / d2_len];
    let p2 = [
        o_w[0] + 0.04 * r_true[0][0] + 0.02 * r_true[2][0],
        o_w[1] + 0.04 * r_true[0][1] + 0.02 * r_true[2][1],
        o_w[2] + 0.04 * r_true[0][2] + 0.02 * r_true[2][2],
    ];
    let secondary = RpsElement::Line { point: p2, direction: d2 };

    // Tertiary point at x_part = 0, y_part = 0.06 m (well above tertiary_tol_m = 1e-6 m).
    let p3 = [
        o_w[0] + 0.06 * r_true[1][0] + 0.01 * r_true[2][0],
        o_w[1] + 0.06 * r_true[1][1] + 0.01 * r_true[2][1],
        o_w[2] + 0.06 * r_true[1][2] + 0.01 * r_true[2][2],
    ];
    let tertiary = RpsElement::Point { position: p3 };

    let tol = Rps321Tolerances::default();
    let sol0 = solve_321_elements(&primary, &secondary, &tertiary, SignedAxis::PosZ, SignedAxis::PosX, tol)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("P5 3-2-1 run 0 failed: {e}")))?;
    let sol1 = solve_321_elements(&primary, &secondary, &tertiary, SignedAxis::PosZ, SignedAxis::PosX, tol)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("P5 3-2-1 run 1 failed: {e}")))?;

    if sol0.report.digest() != sol1.report.digest()
        || mat3_to_bits(&sol0.transform.r()) != mat3_to_bits(&sol1.transform.r())
        || vec3_to_bits(&sol0.transform.t()) != vec3_to_bits(&sol1.transform.t())
        || vec3_to_bits(&sol0.origin_world) != vec3_to_bits(&sol1.origin_world)
    {
        return Err(NorthStarError::new("NS-ANTI-GAME", "P5 3-2-1 2-run D0 digest/transform mismatch"));
    }

    let r_sol = sol0.transform.r();
    let t_sol = sol0.transform.t();
    let theta_err = rotation_angle_err_rad(&r_sol, &r_true, "P5 3-2-1")?;
    if theta_err > 1e-11 {
        return Err(NorthStarError::new(
            "NS-ORACLE",
            format!("P5 3-2-1 rotation error {theta_err:.3e} rad > 1e-11 rad"),
        ));
    }

    let origin_err = ((sol0.origin_world[0] - o_w[0]).powi(2)
        + (sol0.origin_world[1] - o_w[1]).powi(2)
        + (sol0.origin_world[2] - o_w[2]).powi(2))
    .sqrt();
    let t_err =
        ((t_sol[0] - t_true[0]).powi(2) + (t_sol[1] - t_true[1]).powi(2) + (t_sol[2] - t_true[2]).powi(2)).sqrt();

    let xf = Transform::Rigid(sol0.transform);
    let mut max_corner_err = 0.0_f64;
    for sx in [-0.05_f64, 0.05_f64] {
        for sy in [-0.04_f64, 0.04_f64] {
            for sz in [-0.03_f64, 0.03_f64] {
                let c_part = [sx, sy, sz];
                // c_world = o_w + R_true^T * c_part
                let c_world = [
                    o_w[0] + r_true[0][0] * sx + r_true[1][0] * sy + r_true[2][0] * sz,
                    o_w[1] + r_true[0][1] * sx + r_true[1][1] * sy + r_true[2][1] * sz,
                    o_w[2] + r_true[0][2] * sx + r_true[1][2] * sy + r_true[2][2] * sz,
                ];
                let mapped = xf
                    .apply_point(&c_world)
                    .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("P5 3-2-1 apply_point failed: {e}")))?;
                let d = ((mapped[0] - c_part[0]).powi(2)
                    + (mapped[1] - c_part[1]).powi(2)
                    + (mapped[2] - c_part[2]).powi(2))
                .sqrt();
                if !d.is_finite() {
                    return Err(NorthStarError::new("NS-ANTI-GAME", "P5 3-2-1 corner error non-finite"));
                }
                if d > max_corner_err {
                    max_corner_err = d;
                }
            }
        }
    }

    let max_err_m = origin_err.max(t_err).max(max_corner_err);
    let err_pm = max_err_m * METRES_TO_PICOMETRES;
    Ok(RawMetric {
        id: "p5.oracle.align_321_exact_err_pm".to_owned(),
        value: round4(err_pm),
        unit: "pm".to_owned(),
        digest: sol0.report.digest().to_string(),
        detail: format!(
            "tilted non-orthogonal 3-2-1; max_err={err_pm:.4} pm (origin={:.4} pm), rot_err={theta_err:.2e} rad, 2-run D0",
            origin_err * METRES_TO_PICOMETRES
        ),
    })
}

fn run_p5_gdt_roundness_mz_oracle() -> Result<RawMetric, NorthStarError> {
    let chain = build_mz_circle_chain()?;
    let n = 256usize;
    let c_true = [0.0375_f64, -0.0235_f64];
    let r0 = 0.015_f64;
    let half_w = 12.5e-6_f64;
    let (pts, outer_idx, inner_idx) = synth_mz_circle_points(n, c_true, r0, half_w, 0x056D_0256);

    let p0 = evaluate_form(FormElement::Circle2d, &pts, &chain, &KrnFitProvider)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("P5 Voronoi MZ run 0 failed: {e}")))?;
    let p1 = evaluate_form(FormElement::Circle2d, &pts, &chain, &KrnFitProvider)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("P5 Voronoi MZ run 1 failed: {e}")))?;

    let (w_err, c_err, r_err) = verify_form_mz_circle(&p0, &outer_idx, &inner_idx, c_true, r0, half_w)?;
    let _ = verify_form_mz_circle(&p1, &outer_idx, &inner_idx, c_true, r0, half_w)?;

    let d0 = p0
        .digest()
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("P5 FormPayload::digest run 0 failed: {e}")))?;
    let d1 = p1
        .digest()
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("P5 FormPayload::digest run 1 failed: {e}")))?;
    if d0 != d1 {
        return Err(NorthStarError::new("NS-ANTI-GAME", "P5 Voronoi MZ 2-run D0 digest mismatch"));
    }

    let max_err_pm = w_err.max(c_err).max(r_err) * METRES_TO_PICOMETRES;
    Ok(RawMetric {
        id: "p5.oracle.gdt_roundness_mz_err_pm".to_owned(),
        value: round4(max_err_pm),
        unit: "pm".to_owned(),
        digest: d0.to_string(),
        detail: format!(
            "{n} pts Voronoi MZ circle; max_err={max_err_pm:.4} pm (width={:.4} pm, center={:.4} pm), 2-run D0",
            w_err * METRES_TO_PICOMETRES,
            c_err * METRES_TO_PICOMETRES
        ),
    })
}

fn run_p5_gdt_zone_oracle() -> Result<RawMetric, NorthStarError> {
    let (pose, r_zone, origin) = build_tilted_zone_pose()?;
    let n = 4_096usize;
    let plane_w = 18.0e-6_f64;
    let cyl_d = 40.0e-6_f64;
    let sphere_d = 60.0e-6_f64;
    let offset_shift = 5.0e-6_f64;
    let offset_w = 30.0e-6_f64;

    let plane_pts = synth_zone_two_planes(n, &r_zone, origin, plane_w, 0x0520_0001);
    let cyl_pts = synth_zone_cylinder(n, &r_zone, origin, cyl_d, 0x0520_0002);
    let sphere_pts = synth_zone_sphere(n, &r_zone, origin, sphere_d, 0x0520_0003);
    let (off_pts, off_devs) = synth_zone_offset(n, &r_zone, origin, offset_shift, offset_w, 0x0520_0004);

    let eval_all = || -> Result<(f64, Vec<u8>), NorthStarError> {
        let cases: [(&str, ZoneShape, ZoneInput<'_>, f64); 4] = [
            ("TwoPlanes", ZoneShape::TwoPlanes, ZoneInput::Points(&plane_pts), plane_w),
            ("Cylinder", ZoneShape::Cylinder, ZoneInput::Points(&cyl_pts), cyl_d),
            ("Sphere", ZoneShape::Sphere, ZoneInput::Points(&sphere_pts), sphere_d),
            (
                "Offset",
                ZoneShape::Offset { disposition_shift: offset_shift },
                ZoneInput::Deviations { points: &off_pts, deviations: &off_devs },
                offset_w,
            ),
        ];

        let mut max_err_m = 0.0_f64;
        let mut raw = Vec::with_capacity(4 * 12);
        for (name, shape, input, expected_size) in cases {
            let u = shape
                .usage(&pose, input)
                .map_err(|e| NorthStarError::new("NS-ORACLE", format!("P5 ZoneShape::{name} usage failed: {e}")))?;
            if u.driving_index as usize != ZONE_DRIVING_PRIMARY {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("P5 ZoneShape::{name} driving_index={} != {ZONE_DRIVING_PRIMARY}", u.driving_index),
                ));
            }
            verify_zone_contains_boundary(shape, &pose, u.size_m, input, name)?;
            let err = (u.size_m - expected_size).abs();
            if !err.is_finite() {
                return Err(NorthStarError::new("NS-ANTI-GAME", format!("P5 ZoneShape::{name} non-finite error")));
            }
            if err > max_err_m {
                max_err_m = err;
            }
            raw.extend_from_slice(&u.size_m.to_bits().to_le_bytes());
            raw.extend_from_slice(&u.driving_index.to_le_bytes());
        }
        Ok((max_err_m, raw))
    };

    let (err0, bytes0) = eval_all()?;
    let (err1, bytes1) = eval_all()?;
    if bytes0 != bytes1 || err0.to_bits() != err1.to_bits() {
        return Err(NorthStarError::new("NS-ANTI-GAME", "P5 tolerance-zone 2-run D0 digest mismatch"));
    }

    let err_pm = err0 * METRES_TO_PICOMETRES;
    Ok(RawMetric {
        id: "p5.oracle.gdt_zone_exact_err_pm".to_owned(),
        value: round4(err_pm),
        unit: "pm".to_owned(),
        digest: digest_bytes(&bytes0).to_string(),
        detail: format!(
            "4096 pts x 4 shapes (TwoPlanes/Cylinder/Sphere/Offset); max_err={err_pm:.4} pm, driving={ZONE_DRIVING_PRIMARY}, 2-run D0"
        ),
    })
}
