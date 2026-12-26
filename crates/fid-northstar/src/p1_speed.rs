//! Pillar P1: Speed, Scale & Deterministic Resource Counters (D-056, `PLAT.HW.SUITE.NSTAR`).
//!
//! Every speed benchmark runs real Metrology Maven crates (`fid-slice`, `fid-fit`, `fid-pkg`)
//! and enforces mandatory **anti-gaming** checks: bit-exact `D0` digest invariance on every
//! repetition and strict finite + unit-vector + analytical ground-truth verification on every fit.
//! Zero `unsafe` code.

use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use fid_align_solve::{
    bestfit, validate as validate_align_constraints, BestfitOutput, BestfitParams, DofLocks, FitStatus, FrameContext,
    LockFrameRef, LoopWarning, Metric as AlignMetric, Reference as AlignReference, Scope as AlignScope, StopCriteria,
    Threshold as AlignThreshold, WeightSpec,
};
use fid_canon::digest_bytes;
use fid_fit::contract::{Fit, FitParams, FittedFeature, Method, PointsView};
use fid_fit::ls_cyl::fit_cylinder;
use fid_fit::ls_lin::PlaneLs;
use fid_geo_dist::{MeshTarget, SignTarget};
use fid_geo_frame::{xform::orthonormality_residual, FrameId, FrameTree, Rigid, Transform};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{FrameRef, Mesh, PointSet};
use fid_gps::dmt::{AlgId, Operator, OperatorChain, OperatorKind, Param};
use fid_gps::form::{evaluate_form, FormAssociation, FormElement, FormPayload, KrnFitProvider};
use fid_gps::zone::shape::{Pose as ZonePose, ZoneInput, ZoneShape};
use fid_slice::{demo_job, run_slice, verify_package_bytes};

use crate::targets::{round2, round4, NorthStarError, RawMetric};

/// Ground-truth origin point on the synthetic tilted plane (metres).
pub const PLANE_ORIGIN_M: [f64; 3] = [0.042_f64, -0.017_f64, 0.115_f64];
/// Ground-truth axis anchor point on the synthetic tilted cylinder (metres).
pub const CYL_ORIGIN_M: [f64; 3] = [0.055_f64, 0.031_f64, -0.024_f64];
/// Planted lowest driving-point index for `fid-gps` tolerance-zone benchmarks (tied with `ZONE_DRIVING_TIE`).
pub const ZONE_DRIVING_PRIMARY: usize = 137;
/// Planted bit-identical tie index for `fid-gps` tolerance-zone lowest-index tie-break verification.
pub const ZONE_DRIVING_TIE: usize = 2911;

/// Deterministic SplitMix64 PRNG (zero external dependency, identical on every architecture).
#[derive(Debug, Clone)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Returns a uniform f64 in `[-1.0, 1.0)`.
    pub fn next_signed(&mut self) -> f64 {
        let u = (self.next_u64() >> 11) as f64 * (1.0 / ((1u64 << 53) as f64));
        2.0 * u - 1.0
    }
}

/// Computes the angle in radians between two 3D vectors after strictly validating finiteness and
/// unit length (`|norm - 1| <= 1e-9`) so `NaN` or scaled vectors never collapse to `0.0 rad`.
///
/// The angle is the arc tangent of cross and dot product. An arc cosine has no value between 0 and
/// 1.5e-8 rad, and the limits here go down to 1e-11 rad.
pub fn verified_axis_angle_rad(a: [f64; 3], b: [f64; 3], label: &str) -> Result<f64, NorthStarError> {
    if !a.iter().all(|v| v.is_finite()) || !b.iter().all(|v| v.is_finite()) {
        return Err(NorthStarError::new("NS-ANTI-GAME", format!("{label} vector contains non-finite component")));
    }
    let na = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    let nb = (b[0] * b[0] + b[1] * b[1] + b[2] * b[2]).sqrt();
    if (na - 1.0).abs() > 1e-9 || (nb - 1.0).abs() > 1e-9 {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!("{label} vector is not unit length (norms {na:.6e}, {nb:.6e})"),
        ));
    }
    let dot = (a[0] * b[0] + a[1] * b[1] + a[2] * b[2]).abs();
    let cross = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let across = (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
    fid_num::f::atan2(across, dot)
        .map_err(|_| NorthStarError::new("NS-ANTI-GAME", format!("{label} angle is non-finite")))
}

/// Runs all Pillar P1 speed, scale and deterministic payload benchmarks.
pub fn run_p1_speed() -> Result<Vec<RawMetric>, NorthStarError> {
    let mut metrics = Vec::new();

    // 1. End-to-end Vertical Slice 0 (inspect -> DRF -> GD&T -> Form 3 CSV -> ZIP -> verify).
    let job = demo_job();
    let warmup =
        run_slice(&job).map_err(|e| NorthStarError::new("NS-ORACLE", format!("fid-slice warmup failed: {e}")))?;
    let expected_pkg_digest = warmup.package_digest.to_string();
    let expected_jrn_head = warmup.journal_head.to_string();
    let pkg_bytes_len = warmup.package_bytes.len();
    let pkg_bytes_copy = warmup.package_bytes.clone();

    let reps = 5usize;
    let mut slice_us = Vec::with_capacity(reps);
    for rep in 0..reps {
        let t0 = Instant::now();
        let out = run_slice(&job)
            .map_err(|e| NorthStarError::new("NS-ORACLE", format!("fid-slice rep {rep} failed: {e}")))?;
        let elapsed_us = t0.elapsed().as_secs_f64() * 1_000_000.0;
        if out.package_digest.to_string() != expected_pkg_digest || out.journal_head.to_string() != expected_jrn_head {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!("fid-slice rep {rep} digest drifted from D0 baseline"),
            ));
        }
        slice_us.push(elapsed_us);
    }
    let slice_med_us = median(&mut slice_us);

    metrics.push(RawMetric {
        id: "p1.slice.end_to_end_us".to_owned(),
        value: round2(slice_med_us),
        unit: "us".to_owned(),
        digest: expected_pkg_digest.clone(),
        detail: format!("median over {reps} D0-verified runs; 4 chars, 6 ZIP members"),
    });

    metrics.push(RawMetric {
        id: "p1.slice.package_bytes".to_owned(),
        value: pkg_bytes_len as f64,
        unit: "bytes".to_owned(),
        digest: expected_pkg_digest.clone(),
        detail: format!("{pkg_bytes_len} bytes verified ZIP Result Package"),
    });

    // 2. Result Package fail-closed verification latency + anti-gaming tamper check.
    let mut tampered = pkg_bytes_copy.clone();
    let mid = tampered.len() / 2;
    if let Some(slot) = tampered.get_mut(mid) {
        *slot ^= 0xFF;
    }
    if verify_package_bytes(&tampered).is_ok() {
        return Err(NorthStarError::new("NS-ANTI-GAME", "tampered Result Package was accepted by PackageReader"));
    }
    let verify_reps = 7usize;
    let mut verify_us = Vec::with_capacity(verify_reps);
    for rep in 0..verify_reps {
        let t0 = Instant::now();
        let members = verify_package_bytes(&pkg_bytes_copy)
            .map_err(|e| NorthStarError::new("NS-ORACLE", format!("pkg verify rep {rep} failed: {e}")))?;
        let dt_us = t0.elapsed().as_secs_f64() * 1_000_000.0;
        if members != 6 {
            return Err(NorthStarError::new("NS-ANTI-GAME", format!("expected 6 verified ZIP members, got {members}")));
        }
        verify_us.push(dt_us);
    }
    let verify_med_us = median(&mut verify_us);
    metrics.push(RawMetric {
        id: "p1.pkg.verify_us".to_owned(),
        value: round2(verify_med_us),
        unit: "us".to_owned(),
        digest: expected_pkg_digest,
        detail: format!("median over {verify_reps} runs; tamper check passed"),
    });

    // 3. Large-scale PlaneLs throughput on 100,000 tilted 3D points.
    let params = FitParams::new(Method::LeastSquares);
    let plane_metric = {
        let n_plane = 100_000usize;
        let (plane_pts, true_normal) = synth_tilted_plane(n_plane, 0x51A0_0001);
        let view = PointsView::new(&plane_pts, None)
            .map_err(|e| NorthStarError::new("NS-ORACLE", format!("plane PointsView failed: {e}")))?;

        let mut plane_secs = Vec::with_capacity(3);
        let mut plane_err_rad = 0.0f64;
        for _ in 0..3 {
            let t0 = Instant::now();
            let res = PlaneLs
                .fit(&view, &params, None)
                .map_err(|e| NorthStarError::new("NS-ORACLE", format!("PlaneLs failed: {e}")))?;
            plane_secs.push(t0.elapsed().as_secs_f64());

            match res.feature {
                FittedFeature::Plane { p, n } => {
                    if !p.iter().all(|v| v.is_finite()) {
                        return Err(NorthStarError::new("NS-ANTI-GAME", "PlaneLs returned non-finite point"));
                    }
                    plane_err_rad = verified_axis_angle_rad(n, true_normal, "PlaneLs normal")?;
                    let origin_dist = ((PLANE_ORIGIN_M[0] - p[0]) * n[0]
                        + (PLANE_ORIGIN_M[1] - p[1]) * n[1]
                        + (PLANE_ORIGIN_M[2] - p[2]) * n[2])
                        .abs();
                    if !origin_dist.is_finite() || plane_err_rad > 1e-11 || origin_dist > 1e-11 {
                        return Err(NorthStarError::new(
                            "NS-ANTI-GAME",
                            format!("PlaneLs oracle failed: angle={plane_err_rad:.3e} rad, dist={origin_dist:.3e} m"),
                        ));
                    }
                }
                _ => {
                    return Err(NorthStarError::new("NS-ANTI-GAME", "PlaneLs returned non-plane feature"));
                }
            }
        }
        let plane_med_s = median(&mut plane_secs).max(1e-9);
        let plane_mpts_s = (n_plane as f64 / 1_000_000.0) / plane_med_s;
        let plane_digest = digest_bytes(format!("plane:{n_plane}:{plane_err_rad:.15e}").as_bytes()).to_string();
        RawMetric {
            id: "p1.fit.plane_100k_mpts_s".to_owned(),
            value: round2(plane_mpts_s),
            unit: "Mpts/s".to_owned(),
            digest: plane_digest,
            detail: format!("{n_plane} pts in {:.2} ms; normal err {:.2e} rad", plane_med_s * 1000.0, plane_err_rad),
        }
    };
    metrics.push(plane_metric);

    // 4. Multi-start CylinderLs throughput on 2,000 tilted bore points.
    let cyl_metric = {
        let n_cyl = 2_000usize;
        let true_r = 0.0125_f64;
        let (cyl_pts, true_axis) = synth_tilted_cylinder(n_cyl, true_r, 0xC710_0002);
        let cyl_view = PointsView::new(&cyl_pts, None)
            .map_err(|e| NorthStarError::new("NS-ORACLE", format!("cylinder PointsView failed: {e}")))?;
        let mut cyl_secs = Vec::with_capacity(3);
        let mut cyl_r_err = 0.0f64;
        let mut cyl_axis_err = 0.0f64;
        for _ in 0..3 {
            let t0 = Instant::now();
            let fit = fit_cylinder(&cyl_view, &params, Some(42))
                .map_err(|e| NorthStarError::new("NS-ORACLE", format!("fit_cylinder failed: {e}")))?;
            cyl_secs.push(t0.elapsed().as_secs_f64());

            match fit.result.feature {
                FittedFeature::Cylinder { p, d, r } => {
                    if !p.iter().all(|v| v.is_finite()) || !r.is_finite() {
                        return Err(NorthStarError::new("NS-ANTI-GAME", "fit_cylinder returned non-finite parameters"));
                    }
                    cyl_r_err = (r - true_r).abs();
                    cyl_axis_err = verified_axis_angle_rad(d, true_axis, "fit_cylinder axis")?;
                    let axis_offset = point_to_line_distance(CYL_ORIGIN_M, p, d);
                    if !axis_offset.is_finite() || cyl_r_err > 1e-9 || cyl_axis_err > 1e-9 || axis_offset > 1e-9 {
                        return Err(NorthStarError::new(
                            "NS-ANTI-GAME",
                            format!(
                                "fit_cylinder oracle error r={cyl_r_err:.3e} m axis={cyl_axis_err:.3e} rad offset={axis_offset:.3e} m"
                            ),
                        ));
                    }
                }
                _ => {
                    return Err(NorthStarError::new("NS-ANTI-GAME", "fit_cylinder returned non-cylinder feature"));
                }
            }
        }
        let cyl_med_s = median(&mut cyl_secs).max(1e-9);
        let cyl_kpts_s = (n_cyl as f64 / 1_000.0) / cyl_med_s;
        let cyl_digest =
            digest_bytes(format!("cyl:{n_cyl}:{cyl_r_err:.15e}:{cyl_axis_err:.15e}").as_bytes()).to_string();
        RawMetric {
            id: "p1.fit.cylinder_2k_kpts_s".to_owned(),
            value: round4(cyl_kpts_s),
            unit: "kpts/s".to_owned(),
            digest: cyl_digest,
            detail: format!(
                "{n_cyl} pts in {:.2} ms; r_err={:.2e} m, axis_err={:.2e} rad",
                cyl_med_s * 1000.0,
                cyl_r_err,
                cyl_axis_err
            ),
        }
    };
    metrics.push(cyl_metric);

    // 5. `fid-align-solve` PointToPlane SE(3) ICP best-fit over 600 gauge-block points.
    metrics.push(run_p1_align_icp_600()?);

    // 6. `fid-gps` Voronoi Minimum-Zone Circularity over 512 points (`fit.circle2d.mz_vor@1.0.0`).
    metrics.push(run_p1_gdt_roundness_mz_512()?);

    // 7. `fid-gps` fixed-pose TwoPlanes + Cylinder tolerance-zone evaluation over 10k tilted points.
    metrics.push(run_p1_gdt_zone_eval_10k()?);

    Ok(metrics)
}

fn run_p1_align_icp_600() -> Result<RawMetric, NorthStarError> {
    let fx = build_gauge_block_icp_fixture(100, 0xA11C_0600)?;
    let n_pts = fx.measured_pts.len();
    let mesh_target = MeshTarget::new(&fx.mesh, &fx.bvh)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("ICP MeshTarget failed: {e}")))?;
    let sign_target = SignTarget::new(mesh_target)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("ICP SignTarget failed: {e}")))?;
    let ps = PointSet::from_points(fx.frame, &fx.measured_pts)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("ICP PointSet failed: {e}")))?;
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
    .map_err(|e| NorthStarError::new("NS-ORACLE", format!("ICP validate constraints failed: {e}")))?;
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

    // Warmup run establishes D0 baseline digest and pose bits.
    let warmup = bestfit(&ps, AlignReference::Mesh(&sign_target), &params, &cancel)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("ICP warmup bestfit failed: {e}")))?;
    let (warm_err_m, warm_theta, _) = verify_icp_output(&warmup, &fx)?;
    if warm_err_m > 1e-12 || warm_theta > 1e-12 {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!("ICP warmup accuracy exceeded 1e-12: err={warm_err_m:.3e} m, theta={warm_theta:.3e} rad"),
        ));
    }
    let expected_digest = warmup.report().digest().to_string();
    let expected_pose =
        warmup.final_pose().ok_or_else(|| NorthStarError::new("NS-ANTI-GAME", "ICP warmup missing final_pose"))?.pose();
    let expected_r_bits = mat3_to_bits(&expected_pose.r());
    let expected_t_bits = vec3_to_bits(&expected_pose.t());

    let reps = 5usize;
    let mut us_samples = Vec::with_capacity(reps);
    for rep in 0..reps {
        let t0 = Instant::now();
        let out = bestfit(&ps, AlignReference::Mesh(&sign_target), &params, &cancel)
            .map_err(|e| NorthStarError::new("NS-ORACLE", format!("ICP rep {rep} failed: {e}")))?;
        let dt_us = t0.elapsed().as_secs_f64() * 1_000_000.0;
        let (err_m, theta_rad, _) = verify_icp_output(&out, &fx)?;
        if err_m > 1e-12 || theta_rad > 1e-12 {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!("ICP rep {rep} accuracy drift: err={err_m:.3e} m, theta={theta_rad:.3e} rad"),
            ));
        }
        let pose =
            out.final_pose().ok_or_else(|| NorthStarError::new("NS-ANTI-GAME", "ICP missing final_pose"))?.pose();
        if out.report().digest().to_string() != expected_digest
            || mat3_to_bits(&pose.r()) != expected_r_bits
            || vec3_to_bits(&pose.t()) != expected_t_bits
        {
            return Err(NorthStarError::new("NS-ANTI-GAME", format!("ICP rep {rep} drifted from D0 baseline")));
        }
        us_samples.push(dt_us);
    }

    let med_us = median(&mut us_samples);
    Ok(RawMetric {
        id: "p1.align.icp_bestfit_us".to_owned(),
        value: round2(med_us),
        unit: "us".to_owned(),
        digest: expected_digest,
        detail: format!(
            "median {reps} D0-verified runs; {n_pts} pts, err={:.3e} m, rot={:.2e} rad",
            warm_err_m, warm_theta
        ),
    })
}

fn run_p1_gdt_roundness_mz_512() -> Result<RawMetric, NorthStarError> {
    let chain = build_mz_circle_chain()?;
    let n = 512usize;
    let c_true = [0.0375_f64, -0.0235_f64];
    let r0 = 0.015_f64;
    let half_w = 50.0e-6_f64;
    let (pts, outer_idx, inner_idx) = synth_mz_circle_points(n, c_true, r0, half_w, 0x6D70_0512);

    let warmup = evaluate_form(FormElement::Circle2d, &pts, &chain, &KrnFitProvider)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("Voronoi MZ warmup failed: {e}")))?;
    let (w_err, c_err, r_err) = verify_form_mz_circle(&warmup, &outer_idx, &inner_idx, c_true, r0, half_w)?;
    let max_warm_err = w_err.max(c_err).max(r_err);
    if max_warm_err > 1e-12 {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!("Voronoi MZ warmup error {max_warm_err:.3e} m > 1e-12 m"),
        ));
    }
    let expected_digest = warmup
        .digest()
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("FormPayload::digest failed: {e}")))?
        .to_string();

    let reps = 5usize;
    let mut us_samples = Vec::with_capacity(reps);
    for rep in 0..reps {
        let t0 = Instant::now();
        let payload = evaluate_form(FormElement::Circle2d, &pts, &chain, &KrnFitProvider)
            .map_err(|e| NorthStarError::new("NS-ORACLE", format!("Voronoi MZ rep {rep} failed: {e}")))?;
        let dt_us = t0.elapsed().as_secs_f64() * 1_000_000.0;
        let (we, ce, re) = verify_form_mz_circle(&payload, &outer_idx, &inner_idx, c_true, r0, half_w)?;
        let me = we.max(ce).max(re);
        if me > 1e-12 {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!("Voronoi MZ rep {rep} error {me:.3e} m > 1e-12 m"),
            ));
        }
        let d = payload
            .digest()
            .map_err(|e| NorthStarError::new("NS-ORACLE", format!("FormPayload::digest rep {rep} failed: {e}")))?
            .to_string();
        if d != expected_digest {
            return Err(NorthStarError::new("NS-ANTI-GAME", format!("Voronoi MZ rep {rep} drifted from D0 digest")));
        }
        us_samples.push(dt_us);
    }

    let med_us = median(&mut us_samples);
    Ok(RawMetric {
        id: "p1.gdt.roundness_mz_us".to_owned(),
        value: round2(med_us),
        unit: "us".to_owned(),
        digest: expected_digest,
        detail: format!("median {reps} D0-verified runs; {n} pts, max_err={max_warm_err:.3e} m"),
    })
}

fn run_p1_gdt_zone_eval_10k() -> Result<RawMetric, NorthStarError> {
    let (pose, r_zone, origin) = build_tilted_zone_pose()?;
    let n = 10_000usize;
    let true_plane_w = 18.0e-6_f64;
    let true_cyl_d = 40.0e-6_f64;
    let plane_pts = synth_zone_two_planes(n, &r_zone, origin, true_plane_w, 0x20CE_0001);
    let cyl_pts = synth_zone_cylinder(n, &r_zone, origin, true_cyl_d, 0x20CE_0002);

    let run_once = || -> Result<(f64, f64, u64, u64), NorthStarError> {
        let u_plane = ZoneShape::TwoPlanes
            .usage(&pose, ZoneInput::Points(&plane_pts))
            .map_err(|e| NorthStarError::new("NS-ORACLE", format!("ZoneShape::TwoPlanes failed: {e}")))?;
        let u_cyl = ZoneShape::Cylinder
            .usage(&pose, ZoneInput::Points(&cyl_pts))
            .map_err(|e| NorthStarError::new("NS-ORACLE", format!("ZoneShape::Cylinder failed: {e}")))?;
        if u_plane.driving_index as usize != ZONE_DRIVING_PRIMARY
            || u_cyl.driving_index as usize != ZONE_DRIVING_PRIMARY
        {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!(
                    "zone driving_index tie-break mismatch: plane={}, cyl={} (expected {ZONE_DRIVING_PRIMARY})",
                    u_plane.driving_index, u_cyl.driving_index
                ),
            ));
        }
        let plane_err = (u_plane.size_m - true_plane_w).abs();
        let cyl_err = (u_cyl.size_m - true_cyl_d).abs();
        if !plane_err.is_finite() || !cyl_err.is_finite() || plane_err > 1e-12 || cyl_err > 1e-12 {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!("zone 10k accuracy exceeded 1e-12 m: plane={plane_err:.3e}, cyl={cyl_err:.3e}"),
            ));
        }
        Ok((plane_err, cyl_err, u_plane.size_m.to_bits(), u_cyl.size_m.to_bits()))
    };

    // Warmup + exact contains/next_down boundary verification.
    let (warm_pe, warm_ce, bits_p, bits_c) = run_once()?;
    let size_p = f64::from_bits(bits_p);
    let size_c = f64::from_bits(bits_c);
    verify_zone_contains_boundary(ZoneShape::TwoPlanes, &pose, size_p, ZoneInput::Points(&plane_pts), "TwoPlanes 10k")?;
    verify_zone_contains_boundary(ZoneShape::Cylinder, &pose, size_c, ZoneInput::Points(&cyl_pts), "Cylinder 10k")?;

    let reps = 5usize;
    let mut us_samples = Vec::with_capacity(reps);
    for rep in 0..reps {
        let t0 = Instant::now();
        let (_pe, _ce, bp, bc) = run_once()?;
        let dt_us = t0.elapsed().as_secs_f64() * 1_000_000.0;
        if bp != bits_p || bc != bits_c {
            return Err(NorthStarError::new("NS-ANTI-GAME", format!("zone 10k rep {rep} drifted from D0 bits")));
        }
        us_samples.push(dt_us);
    }

    let med_us = median(&mut us_samples);
    let digest =
        digest_bytes(format!("zone10k:{n}:{bits_p:016x}:{bits_c:016x}:{ZONE_DRIVING_PRIMARY}").as_bytes()).to_string();
    Ok(RawMetric {
        id: "p1.gdt.zone_eval_10k_us".to_owned(),
        value: round2(med_us),
        unit: "us".to_owned(),
        digest,
        detail: format!(
            "median {reps} runs; {n} pts TwoPlanes+Cylinder, max_err={:.3e} m, driving={ZONE_DRIVING_PRIMARY}",
            warm_pe.max(warm_ce)
        ),
    })
}

/// Exact rational SO(3) rotation matrix from non-zero quaternion `[a, b, c, d]`.
pub fn quat_rotation(q: [f64; 4]) -> [[f64; 3]; 3] {
    let [a, b, c, d] = q;
    let nq = a * a + b * b + c * c + d * d;
    [
        [(a * a + b * b - c * c - d * d) / nq, 2.0 * (b * c - a * d) / nq, 2.0 * (b * d + a * c) / nq],
        [2.0 * (b * c + a * d) / nq, (a * a - b * b + c * c - d * d) / nq, 2.0 * (c * d - a * b) / nq],
        [2.0 * (b * d - a * c) / nq, 2.0 * (c * d + a * b) / nq, (a * a - b * b - c * c + d * d) / nq],
    ]
}

/// Strictly validates that `r` is a proper finite SO(3) rotation (`||R^T R - I|| <= 1e-12` and
/// `|det(R) - 1| <= 1e-12`, rejecting reflections `det == -1` and non-orthonormal matrices).
pub fn verify_so3_rotation(r: &[[f64; 3]; 3], label: &str) -> Result<(), NorthStarError> {
    if !r.iter().all(|row| row.iter().all(|v| v.is_finite())) {
        return Err(NorthStarError::new("NS-ANTI-GAME", format!("{label} rotation contains non-finite entry")));
    }
    let ortho_res = orthonormality_residual(r)
        .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("{label} orthonormality error: {e}")))?;
    if !ortho_res.is_finite() || ortho_res > 1e-12 {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!("{label} rotation not orthonormal (residual {ortho_res:.3e} > 1e-12)"),
        ));
    }
    let det = r[0][0] * (r[1][1] * r[2][2] - r[1][2] * r[2][1]) - r[0][1] * (r[1][0] * r[2][2] - r[1][2] * r[2][0])
        + r[0][2] * (r[1][0] * r[2][1] - r[1][1] * r[2][0]);
    if !det.is_finite() || (det - 1.0).abs() > 1e-12 {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!("{label} rotation determinant {det:.6} != +1 (improper reflection or scaling)"),
        ));
    }
    Ok(())
}

/// Geodesic SO(3) rotation angle error (radians) between `r_fit` and `r_true`, validating SO(3).
pub fn rotation_angle_err_rad(
    r_fit: &[[f64; 3]; 3],
    r_true: &[[f64; 3]; 3],
    label: &str,
) -> Result<f64, NorthStarError> {
    verify_so3_rotation(r_fit, label)?;
    verify_so3_rotation(r_true, label)?;
    let mut delta = [[0.0_f64; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            delta[i][j] = r_fit[i][0] * r_true[j][0] + r_fit[i][1] * r_true[j][1] + r_fit[i][2] * r_true[j][2];
        }
    }
    let s = ((delta[2][1] - delta[1][2]).powi(2)
        + (delta[0][2] - delta[2][0]).powi(2)
        + (delta[1][0] - delta[0][1]).powi(2))
    .sqrt()
        * 0.5;
    let c = ((delta[0][0] + delta[1][1] + delta[2][2]) - 1.0) * 0.5;
    let angle = s.atan2(c);
    if !angle.is_finite() {
        return Err(NorthStarError::new("NS-ANTI-GAME", format!("{label} geodesic angle is non-finite")));
    }
    Ok(angle)
}

/// Exact analytical SE(3) gauge-block fixture for `fid-align-solve::icp::bestfit`.
pub struct GaugeBlockFixture {
    pub frame: FrameRef,
    pub mesh: Mesh,
    pub bvh: PrimitiveBvh,
    pub true_r: [[f64; 3]; 3],
    pub true_t: [f64; 3],
    pub surface_pts: Vec<[f64; 3]>,
    pub measured_pts: Vec<[f64; 3]>,
}

/// Builds a closed outward-CCW dyadic gauge-block mesh and `6 * per_face` exact tilted measured
/// points inset `8 mm` from box edges (`> 5.762 mm` max initial corner shift).
pub fn build_gauge_block_icp_fixture(per_face: usize, seed: u64) -> Result<GaugeBlockFixture, NorthStarError> {
    let frame = FrameRef::from_bytes([0xA1; 16]);
    let lo = [0.0_f64, -0.078125_f64, 0.0078125_f64];
    let hi = [0.125_f64, 0.015625_f64, 0.0546875_f64];
    let verts: [[f64; 3]; 8] = [
        [lo[0], lo[1], lo[2]],
        [hi[0], lo[1], lo[2]],
        [lo[0], hi[1], lo[2]],
        [hi[0], hi[1], lo[2]],
        [lo[0], lo[1], hi[2]],
        [hi[0], lo[1], hi[2]],
        [lo[0], hi[1], hi[2]],
        [hi[0], hi[1], hi[2]],
    ];
    let tris: [[u64; 3]; 12] = [
        [0, 4, 6],
        [0, 6, 2],
        [1, 3, 7],
        [1, 7, 5],
        [0, 1, 5],
        [0, 5, 4],
        [2, 6, 7],
        [2, 7, 3],
        [0, 2, 3],
        [0, 3, 1],
        [4, 5, 7],
        [4, 7, 6],
    ];
    let mesh = Mesh::from_points(frame, &verts, &tris)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("gauge-block Mesh::from_points failed: {e}")))?;
    let prim_ids: Vec<u64> = (0..12u64).collect();
    let bvh = PrimitiveBvh::build(&mesh, &prim_ids, 1)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("gauge-block PrimitiveBvh::build failed: {e}")))?;

    let true_r = quat_rotation([160.0, 2.0, -3.0, 1.0]);
    let true_t = [3.0 / 2048.0, -5.0 / 4096.0, 1.0 / 1024.0];
    let true_pose = Rigid::new(true_r, true_t)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("gauge-block Rigid::new failed: {e}")))?;
    let inv_pose = Transform::Rigid(true_pose)
        .inverse()
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("gauge-block Transform::inverse failed: {e}")))?;

    let margin = 0.008_f64;
    let mut rng = SplitMix64::new(seed);
    let mut surface_pts = Vec::with_capacity(6 * per_face);
    let mut measured_pts = Vec::with_capacity(6 * per_face);
    for axis in 0..3usize {
        let u_ax = (axis + 1) % 3;
        let v_ax = (axis + 2) % 3;
        for side in 0..2usize {
            let fixed = if side == 0 { lo[axis] } else { hi[axis] };
            for _ in 0..per_face {
                let fu = 0.5 * (rng.next_signed() + 1.0);
                let fv = 0.5 * (rng.next_signed() + 1.0);
                let mut p = [0.0_f64; 3];
                p[axis] = fixed;
                p[u_ax] = (lo[u_ax] + margin) + fu * ((hi[u_ax] - margin) - (lo[u_ax] + margin));
                p[v_ax] = (lo[v_ax] + margin) + fv * ((hi[v_ax] - margin) - (lo[v_ax] + margin));
                let x = inv_pose
                    .apply_point(&p)
                    .map_err(|e| NorthStarError::new("NS-ORACLE", format!("ICP inverse apply_point failed: {e}")))?;
                surface_pts.push(p);
                measured_pts.push(x);
            }
        }
    }

    Ok(GaugeBlockFixture { frame, mesh, bvh, true_r, true_t, surface_pts, measured_pts })
}

/// Validates a converged `fid-align-solve::bestfit` output against analytical ground truth.
/// Returns `(max_linear_err_m, theta_err_rad, dt_m)`.
pub fn verify_icp_output(out: &BestfitOutput, fx: &GaugeBlockFixture) -> Result<(f64, f64, f64), NorthStarError> {
    if out.status() != FitStatus::Ok {
        return Err(NorthStarError::new("NS-ANTI-GAME", format!("ICP status={:?} != FitStatus::Ok", out.status())));
    }
    for w in out.warnings() {
        match *w {
            LoopWarning::FinalStateUnobservable { count, weakest } => {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("ICP final state unobservable: count={count}, weakest={weakest:?}"),
                ));
            }
            LoopWarning::ConvergedAboveBest { best_objective, .. } => {
                let fin_obj =
                    out.iterations().get(out.pose_iteration() as usize).map_or(f64::INFINITY, |row| row.objective);
                if !best_objective.is_finite() || !fin_obj.is_finite() || best_objective > 1e-26 || fin_obj > 1e-26 {
                    return Err(NorthStarError::new(
                        "NS-ANTI-GAME",
                        format!("ICP converged above best above machine epsilon: best={best_objective:.3e}, fin={fin_obj:.3e}"),
                    ));
                }
            }
        }
    }
    if out.report().stats().n_used() != fx.measured_pts.len() as u64 {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!("ICP n_used={} != {}", out.report().stats().n_used(), fx.measured_pts.len()),
        ));
    }
    let pose =
        out.final_pose().ok_or_else(|| NorthStarError::new("NS-ANTI-GAME", "ICP missing certified final_pose"))?.pose();
    let r_fit = pose.r();
    let t_fit = pose.t();
    if !t_fit.iter().all(|v| v.is_finite()) {
        return Err(NorthStarError::new("NS-ANTI-GAME", "ICP returned non-finite translation"));
    }
    let theta_err_rad = rotation_angle_err_rad(&r_fit, &fx.true_r, "ICP pose")?;
    if theta_err_rad > 1e-11 {
        return Err(NorthStarError::new(
            "NS-ORACLE",
            format!("ICP rotation error {theta_err_rad:.3e} rad > 1e-11 rad"),
        ));
    }
    let dt_m =
        ((t_fit[0] - fx.true_t[0]).powi(2) + (t_fit[1] - fx.true_t[1]).powi(2) + (t_fit[2] - fx.true_t[2]).powi(2))
            .sqrt();
    let xf = Transform::Rigid(pose);
    let mut max_pt_err_m = 0.0_f64;
    for (x_i, p_i) in fx.measured_pts.iter().zip(fx.surface_pts.iter()) {
        let mapped = xf
            .apply_point(x_i)
            .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("ICP apply_point failed: {e}")))?;
        let d = ((mapped[0] - p_i[0]).powi(2) + (mapped[1] - p_i[1]).powi(2) + (mapped[2] - p_i[2]).powi(2)).sqrt();
        if !d.is_finite() {
            return Err(NorthStarError::new("NS-ANTI-GAME", "ICP mapped point residual is non-finite"));
        }
        if d > max_pt_err_m {
            max_pt_err_m = d;
        }
    }
    let rep_max_m = out
        .report()
        .stats()
        .max_abs()
        .map(|l| l.value())
        .ok_or_else(|| NorthStarError::new("NS-ANTI-GAME", "ICP report missing max_abs"))?;
    if !rep_max_m.is_finite() || !dt_m.is_finite() {
        return Err(NorthStarError::new("NS-ANTI-GAME", "ICP error metrics non-finite"));
    }
    Ok((dt_m.max(max_pt_err_m).max(rep_max_m), theta_err_rad, dt_m))
}

/// Builds the DMT `OperatorChain` requesting `fit.circle2d.mz_vor@1.0.0` (Voronoi MZ Circularity).
pub fn build_mz_circle_chain() -> Result<OperatorChain, NorthStarError> {
    let mut params = BTreeMap::new();
    params.insert("min_points".to_owned(), Param::Int(4));
    let alg = AlgId::parse("fit.circle2d.mz_vor@1.0.0")
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("AlgId parse failed: {e}")))?;
    let op = Operator::new(OperatorKind::Association, alg, params)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("Operator::new failed: {e}")))?;
    OperatorChain::new("default", vec![op])
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("OperatorChain::new failed: {e}")))
}

/// Generates `n` 2D circle points (`z = 0`) with 3 interlaced outer contacts at `r0 + half_width`
/// and 3 interlaced inner contacts at `r0 - half_width`, guaranteeing a unique global MZ annulus.
pub fn synth_mz_circle_points(
    n: usize,
    c_true: [f64; 2],
    r0: f64,
    half_width: f64,
    seed: u64,
) -> (Vec<[f64; 3]>, [usize; 3], [usize; 3]) {
    let alpha0 = 0.1 * std::f64::consts::PI;
    let tau = std::f64::consts::TAU;
    let pi = std::f64::consts::PI;
    let outer_indices = [n / 7, 3 * n / 7, 5 * n / 7];
    let inner_indices = [2 * n / 7, 4 * n / 7, 6 * n / 7];

    let mut rng = SplitMix64::new(seed);
    let mut pts = Vec::with_capacity(n);
    for i in 0..n {
        let ang = ((i as f64) / (n as f64)) * tau + rng.next_signed() * (0.25 * pi / (n as f64));
        let r = r0 + rng.next_signed() * (0.85 * half_width);
        let (s, c) = ang.sin_cos();
        pts.push([c_true[0] + r * c, c_true[1] + r * s, 0.0]);
    }
    for (k, &idx) in outer_indices.iter().enumerate() {
        let ang = alpha0 + (k as f64) * (tau / 3.0);
        let (s, c) = ang.sin_cos();
        let r = r0 + half_width;
        pts[idx] = [c_true[0] + r * c, c_true[1] + r * s, 0.0];
    }
    for (k, &idx) in inner_indices.iter().enumerate() {
        let ang = alpha0 + ((2 * k + 1) as f64) * (pi / 3.0);
        let (s, c) = ang.sin_cos();
        let r = r0 - half_width;
        pts[idx] = [c_true[0] + r * c, c_true[1] + r * s, 0.0];
    }
    (pts, outer_indices, inner_indices)
}

/// Strictly validates a Voronoi Minimum-Zone Circularity [`FormPayload`] against anti-gaming rules
/// (rejecting `LeastSquares` fallback, `ConservativeUpperBound`/`LocalOptimumOnly` flags, wrong
/// algorithm ID, or non-contact peak/valley indices). Returns `(width_err_m, center_err_m, radius_err_m)`.
pub fn verify_form_mz_circle(
    payload: &FormPayload,
    outer_indices: &[usize],
    inner_indices: &[usize],
    c_true: [f64; 2],
    r0: f64,
    half_width: f64,
) -> Result<(f64, f64, f64), NorthStarError> {
    if payload.association != FormAssociation::MinimumZone {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!("expected FormAssociation::MinimumZone, got {:?}", payload.association),
        ));
    }
    if !payload.flags.is_empty() {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!("Voronoi MZ returned fallback/caveat flags: {:?}", payload.flags),
        ));
    }
    if payload.algorithm_id != "fit.circle2d.mz_vor@1.0.0" {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!("unexpected form algorithm_id '{}'", payload.algorithm_id),
        ));
    }
    if !outer_indices.contains(&payload.peak_index) || !inner_indices.contains(&payload.valley_index) {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!(
                "peak/valley ({}, {}) not in planted contact sets ({outer_indices:?}, {inner_indices:?})",
                payload.peak_index, payload.valley_index
            ),
        ));
    }
    if !payload.value_si.is_finite() {
        return Err(NorthStarError::new("NS-ANTI-GAME", "FormPayload::value_si is non-finite"));
    }
    match payload.reference {
        FittedFeature::Circle2 { c, r } => {
            if !c[0].is_finite() || !c[1].is_finite() || !r.is_finite() {
                return Err(NorthStarError::new("NS-ANTI-GAME", "FittedFeature::Circle2 has non-finite field"));
            }
            let width_err = (payload.value_si - 2.0 * half_width).abs();
            let center_err = (c[0] - c_true[0]).hypot(c[1] - c_true[1]);
            let radius_err = (r - r0).abs();
            Ok((width_err, center_err, radius_err))
        }
        _ => Err(NorthStarError::new("NS-ANTI-GAME", "expected FittedFeature::Circle2 from evaluate_form")),
    }
}

/// Tilted zone pose `(ZonePose, rotation_matrix, origin_m)`.
pub type TiltedZonePose = (ZonePose, [[f64; 3]; 3], [f64; 3]);

/// Exact rational tilted pose for `fid-gps::zone::shape` benchmarks (`q = (7, 2, -3, 1)`).
pub fn build_tilted_zone_pose() -> Result<TiltedZonePose, NorthStarError> {
    let r_zone = quat_rotation([7.0, 2.0, -3.0, 1.0]);
    let origin = [0.0625_f64, -0.03125_f64, 0.046875_f64];
    let rigid = Rigid::new(r_zone, origin)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("zone Rigid::new failed: {e}")))?;
    Ok((ZonePose::from_rigid(&rigid), r_zone, origin))
}

fn zone_basis_cols(r: &[[f64; 3]; 3]) -> ([f64; 3], [f64; 3], [f64; 3]) {
    ([r[0][0], r[1][0], r[2][0]], [r[0][1], r[1][1], r[2][1]], [r[0][2], r[1][2], r[2][2]])
}

/// Synthesizes `n` tilted 3D points for `ZoneShape::TwoPlanes` with exact width `width_m` and
/// bit-identical planted maxima at `ZONE_DRIVING_PRIMARY` and `ZONE_DRIVING_TIE`.
pub fn synth_zone_two_planes(n: usize, r: &[[f64; 3]; 3], origin: [f64; 3], width_m: f64, seed: u64) -> Vec<[f64; 3]> {
    let (u, v, w) = zone_basis_cols(r);
    let h = 0.5 * width_m;
    let mut rng = SplitMix64::new(seed);
    let mut pts = Vec::with_capacity(n);
    for _ in 0..n {
        let su = rng.next_signed() * 0.05;
        let sv = rng.next_signed() * 0.05;
        let sw = rng.next_signed() * (0.85 * h);
        pts.push([
            origin[0] + su * u[0] + sv * v[0] + sw * w[0],
            origin[1] + su * u[1] + sv * v[1] + sw * w[1],
            origin[2] + su * u[2] + sv * v[2] + sw * w[2],
        ]);
    }
    let peak = [
        origin[0] + 0.01 * u[0] - 0.02 * v[0] + h * w[0],
        origin[1] + 0.01 * u[1] - 0.02 * v[1] + h * w[1],
        origin[2] + 0.01 * u[2] - 0.02 * v[2] + h * w[2],
    ];
    if ZONE_DRIVING_PRIMARY < n {
        pts[ZONE_DRIVING_PRIMARY] = peak;
    }
    if ZONE_DRIVING_TIE < n {
        pts[ZONE_DRIVING_TIE] = peak;
    }
    pts
}

/// Synthesizes `n` tilted 3D points for `ZoneShape::Cylinder` with exact diameter `diam_m` and
/// bit-identical planted maxima at `ZONE_DRIVING_PRIMARY` and `ZONE_DRIVING_TIE`.
pub fn synth_zone_cylinder(n: usize, r: &[[f64; 3]; 3], origin: [f64; 3], diam_m: f64, seed: u64) -> Vec<[f64; 3]> {
    let (u, v, w) = zone_basis_cols(r);
    let rad = 0.5 * diam_m;
    let mut rng = SplitMix64::new(seed);
    let mut pts = Vec::with_capacity(n);
    for _ in 0..n {
        let ang = rng.next_signed() * std::f64::consts::PI;
        let (s, c) = ang.sin_cos();
        let rho = (0.5 * (rng.next_signed() + 1.0)) * (0.85 * rad);
        let z = rng.next_signed() * 0.05;
        pts.push([
            origin[0] + rho * (c * u[0] + s * v[0]) + z * w[0],
            origin[1] + rho * (c * u[1] + s * v[1]) + z * w[1],
            origin[2] + rho * (c * u[2] + s * v[2]) + z * w[2],
        ]);
    }
    // 0.6^2 + 0.8^2 = 1.0 exactly in binary64.
    let peak = [
        origin[0] + rad * (0.6 * u[0] + 0.8 * v[0]) + 0.015 * w[0],
        origin[1] + rad * (0.6 * u[1] + 0.8 * v[1]) + 0.015 * w[1],
        origin[2] + rad * (0.6 * u[2] + 0.8 * v[2]) + 0.015 * w[2],
    ];
    if ZONE_DRIVING_PRIMARY < n {
        pts[ZONE_DRIVING_PRIMARY] = peak;
    }
    if ZONE_DRIVING_TIE < n {
        pts[ZONE_DRIVING_TIE] = peak;
    }
    pts
}

/// Synthesizes `n` tilted 3D points for `ZoneShape::Sphere` with exact diameter `diam_m` and
/// bit-identical planted maxima at `ZONE_DRIVING_PRIMARY` and `ZONE_DRIVING_TIE`.
pub fn synth_zone_sphere(n: usize, r: &[[f64; 3]; 3], origin: [f64; 3], diam_m: f64, seed: u64) -> Vec<[f64; 3]> {
    let (u, v, w) = zone_basis_cols(r);
    let rad = 0.5 * diam_m;
    let mut rng = SplitMix64::new(seed);
    let mut pts = Vec::with_capacity(n);
    for _ in 0..n {
        let a = rng.next_signed();
        let b = rng.next_signed();
        let c = rng.next_signed();
        let len = (a * a + b * b + c * c).sqrt().max(1e-6);
        let rho = (0.5 * (rng.next_signed() + 1.0)) * (0.85 * rad);
        let (du, dv, dw) = (rho * a / len, rho * b / len, rho * c / len);
        pts.push([
            origin[0] + du * u[0] + dv * v[0] + dw * w[0],
            origin[1] + du * u[1] + dv * v[1] + dw * w[1],
            origin[2] + du * u[2] + dv * v[2] + dw * w[2],
        ]);
    }
    // Pythagorean quadruple: (3/13)^2 + (4/13)^2 + (12/13)^2 = 169/169 = 1.0.
    let (pu, pv, pw) = (rad * (3.0 / 13.0), rad * (4.0 / 13.0), rad * (12.0 / 13.0));
    let peak = [
        origin[0] + pu * u[0] + pv * v[0] + pw * w[0],
        origin[1] + pu * u[1] + pv * v[1] + pw * w[1],
        origin[2] + pu * u[2] + pv * v[2] + pw * w[2],
    ];
    if ZONE_DRIVING_PRIMARY < n {
        pts[ZONE_DRIVING_PRIMARY] = peak;
    }
    if ZONE_DRIVING_TIE < n {
        pts[ZONE_DRIVING_TIE] = peak;
    }
    pts
}

/// Synthesizes `n` tilted 3D points + signed deviations for `ZoneShape::Offset` with exact width
/// `width_m` around `shift_m` and bit-identical planted maxima at `ZONE_DRIVING_PRIMARY` / `ZONE_DRIVING_TIE`.
pub fn synth_zone_offset(
    n: usize,
    r: &[[f64; 3]; 3],
    origin: [f64; 3],
    shift_m: f64,
    width_m: f64,
    seed: u64,
) -> (Vec<[f64; 3]>, Vec<f64>) {
    let (u, v, _w) = zone_basis_cols(r);
    let h = 0.5 * width_m;
    let mut rng = SplitMix64::new(seed);
    let mut pts = Vec::with_capacity(n);
    let mut devs = Vec::with_capacity(n);
    for _ in 0..n {
        let su = rng.next_signed() * 0.05;
        let sv = rng.next_signed() * 0.05;
        pts.push([
            origin[0] + su * u[0] + sv * v[0],
            origin[1] + su * u[1] + sv * v[1],
            origin[2] + su * u[2] + sv * v[2],
        ]);
        devs.push(shift_m + rng.next_signed() * (0.85 * h));
    }
    let peak_dev = shift_m + h;
    if ZONE_DRIVING_PRIMARY < n {
        devs[ZONE_DRIVING_PRIMARY] = peak_dev;
    }
    if ZONE_DRIVING_TIE < n {
        devs[ZONE_DRIVING_TIE] = peak_dev;
    }
    (pts, devs)
}

/// Verifies exact binary64 containment boundary: `contains(size) == Ok(true)` and
/// `contains(size.next_down()) == Ok(false)`.
pub fn verify_zone_contains_boundary(
    shape: ZoneShape,
    pose: &ZonePose,
    size_m: f64,
    input: ZoneInput<'_>,
    label: &str,
) -> Result<(), NorthStarError> {
    let at_size = shape
        .contains(pose, size_m, input)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("{label} contains(size) failed: {e}")))?;
    let below_size = shape
        .contains(pose, size_m.next_down(), input)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("{label} contains(size.next_down()) failed: {e}")))?;
    if !at_size || below_size {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!("{label} boundary mismatch: contains(size)={at_size}, contains(next_down)={below_size}"),
        ));
    }
    Ok(())
}

pub fn mat3_to_bits(m: &[[f64; 3]; 3]) -> [[u64; 3]; 3] {
    [
        [m[0][0].to_bits(), m[0][1].to_bits(), m[0][2].to_bits()],
        [m[1][0].to_bits(), m[1][1].to_bits(), m[1][2].to_bits()],
        [m[2][0].to_bits(), m[2][1].to_bits(), m[2][2].to_bits()],
    ]
}

pub fn vec3_to_bits(v: &[f64; 3]) -> [u64; 3] {
    [v[0].to_bits(), v[1].to_bits(), v[2].to_bits()]
}

/// Orthogonal distance from 3D point `q` to the line through `p` with unit direction `d`.
pub fn point_to_line_distance(q: [f64; 3], p: [f64; 3], d: [f64; 3]) -> f64 {
    let w = [q[0] - p[0], q[1] - p[1], q[2] - p[2]];
    let proj = w[0] * d[0] + w[1] * d[1] + w[2] * d[2];
    let rx = w[0] - proj * d[0];
    let ry = w[1] - proj * d[1];
    let rz = w[2] - proj * d[2];
    (rx * rx + ry * ry + rz * rz).sqrt()
}

/// Generates `n` exact points lying on a non-axis-aligned tilted 3D plane passing through `PLANE_ORIGIN_M`.
pub fn synth_tilted_plane(n: usize, seed: u64) -> (Vec<f64>, [f64; 3]) {
    let raw_n = [0.3_f64, -0.5_f64, 0.812403840463596_f64];
    let nlen = (raw_n[0] * raw_n[0] + raw_n[1] * raw_n[1] + raw_n[2] * raw_n[2]).sqrt();
    let normal = [raw_n[0] / nlen, raw_n[1] / nlen, raw_n[2] / nlen];
    let (u, v) = ortho_basis(normal);
    let p0 = PLANE_ORIGIN_M;

    let mut rng = SplitMix64::new(seed);
    let mut pts = Vec::with_capacity(n * 3);
    for _ in 0..n {
        let su = rng.next_signed() * 0.25;
        let sv = rng.next_signed() * 0.25;
        pts.push(p0[0] + su * u[0] + sv * v[0]);
        pts.push(p0[1] + su * u[1] + sv * v[1]);
        pts.push(p0[2] + su * u[2] + sv * v[2]);
    }
    (pts, normal)
}

/// Generates `n` exact points lying on a non-axis-aligned tilted 3D cylinder of radius `radius_m`.
pub fn synth_tilted_cylinder(n: usize, radius_m: f64, seed: u64) -> (Vec<f64>, [f64; 3]) {
    let raw_d = [0.25_f64, 0.35_f64, 0.902773504263389_f64];
    let dlen = (raw_d[0] * raw_d[0] + raw_d[1] * raw_d[1] + raw_d[2] * raw_d[2]).sqrt();
    let axis = [raw_d[0] / dlen, raw_d[1] / dlen, raw_d[2] / dlen];
    let (u, v) = ortho_basis(axis);
    let p0 = CYL_ORIGIN_M;

    let mut rng = SplitMix64::new(seed);
    let mut pts = Vec::with_capacity(n * 3);
    let tau = std::f64::consts::TAU;
    for i in 0..n {
        let theta = ((i as f64) / (n as f64)) * tau * 37.0 + rng.next_signed() * 0.01;
        let z = rng.next_signed() * 0.040;
        let (s, c) = theta.sin_cos();
        pts.push(p0[0] + z * axis[0] + radius_m * (c * u[0] + s * v[0]));
        pts.push(p0[1] + z * axis[1] + radius_m * (c * u[1] + s * v[1]));
        pts.push(p0[2] + z * axis[2] + radius_m * (c * u[2] + s * v[2]));
    }
    (pts, axis)
}

fn ortho_basis(w: [f64; 3]) -> ([f64; 3], [f64; 3]) {
    let ref_v = if w[0].abs() < 0.8 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let ux = w[1] * ref_v[2] - w[2] * ref_v[1];
    let uy = w[2] * ref_v[0] - w[0] * ref_v[2];
    let uz = w[0] * ref_v[1] - w[1] * ref_v[0];
    let ulen = (ux * ux + uy * uy + uz * uz).sqrt();
    let u = [ux / ulen, uy / ulen, uz / ulen];
    let v = [w[1] * u[2] - w[2] * u[1], w[2] * u[0] - w[0] * u[2], w[0] * u[1] - w[1] * u[0]];
    (u, v)
}

fn median(samples: &mut [f64]) -> f64 {
    samples.sort_by(f64::total_cmp);
    let n = samples.len();
    if n == 0 {
        return 0.0;
    }
    if n % 2 == 1 {
        samples[n / 2]
    } else {
        0.5 * (samples[n / 2 - 1] + samples[n / 2])
    }
}
