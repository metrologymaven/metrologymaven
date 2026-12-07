//! Pillar P5: Metrology Truth & Cross-Platform Determinism Oracle (D-056, `PLAT.HW.SUITE.NSTAR`).
//!
//! Verifies sub-picometre accuracy of `fid-fit` across **all** generated points on exact
//! non-axis-aligned tilted 3D geometries (enforcing finite unit vectors, normal/axis tilt,
//! axis offset, radius, and max point-to-surface residual) plus multi-run bit-exact `D0`
//! SHA-256 package & journal determinism on `fid-slice`.

use fid_canon::digest_bytes;
use fid_fit::contract::{Fit, FitParams, FittedFeature, Method, PointsView};
use fid_fit::ls_cyl::fit_cylinder;
use fid_fit::ls_lin::PlaneLs;
use fid_slice::{demo_job, run_slice};

use crate::p1_speed::{
    point_to_line_distance, synth_tilted_cylinder, synth_tilted_plane, verified_axis_angle_rad, CYL_ORIGIN_M,
    PLANE_ORIGIN_M,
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
            for chunk in plane_pts.chunks_exact(3) {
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
            for chunk in cyl_pts.chunks_exact(3) {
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

    Ok(metrics)
}
