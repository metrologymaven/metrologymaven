//! Pillar P1: Speed, Scale & Deterministic Resource Counters (D-056, `PLAT.HW.SUITE.NSTAR`).
//!
//! Every speed benchmark runs real Metrology Maven crates (`fid-slice`, `fid-fit`, `fid-pkg`)
//! and enforces mandatory **anti-gaming** checks: bit-exact `D0` digest invariance on every
//! repetition and strict finite + unit-vector + analytical ground-truth verification on every fit.
//! Zero `unsafe` code.

use std::time::Instant;

use fid_canon::digest_bytes;
use fid_fit::contract::{Fit, FitParams, FittedFeature, Method, PointsView};
use fid_fit::ls_cyl::fit_cylinder;
use fid_fit::ls_lin::PlaneLs;
use fid_slice::{demo_job, run_slice, verify_package_bytes};

use crate::targets::{round2, round4, NorthStarError, RawMetric};

/// Ground-truth origin point on the synthetic tilted plane (metres).
pub const PLANE_ORIGIN_M: [f64; 3] = [0.042_f64, -0.017_f64, 0.115_f64];
/// Ground-truth axis anchor point on the synthetic tilted cylinder (metres).
pub const CYL_ORIGIN_M: [f64; 3] = [0.055_f64, 0.031_f64, -0.024_f64];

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
    let clamped = if dot > 1.0 { 1.0 } else { dot };
    let angle = clamped.acos();
    if !angle.is_finite() {
        return Err(NorthStarError::new("NS-ANTI-GAME", format!("{label} angle is non-finite")));
    }
    Ok(angle)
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
    let n_plane = 100_000usize;
    let (plane_pts, true_normal) = synth_tilted_plane(n_plane, 0x51A0_0001);
    let view = PointsView::new(&plane_pts, None)
        .map_err(|e| NorthStarError::new("NS-ORACLE", format!("plane PointsView failed: {e}")))?;
    let params = FitParams::new(Method::LeastSquares);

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
    metrics.push(RawMetric {
        id: "p1.fit.plane_100k_mpts_s".to_owned(),
        value: round2(plane_mpts_s),
        unit: "Mpts/s".to_owned(),
        digest: plane_digest,
        detail: format!("{n_plane} pts in {:.2} ms; normal err {:.2e} rad", plane_med_s * 1000.0, plane_err_rad),
    });

    // 4. Multi-start CylinderLs throughput on 2,000 tilted bore points.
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
    let cyl_digest = digest_bytes(format!("cyl:{n_cyl}:{cyl_r_err:.15e}:{cyl_axis_err:.15e}").as_bytes()).to_string();
    metrics.push(RawMetric {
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
    });

    Ok(metrics)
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
