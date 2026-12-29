//! Performance-optimization safety net for `fid-fit` (Targets #11, #12, #14):
//! - `PlaneLs`: catastrophic-cancellation resistance at 10^5 m offset (cancellation-free axis angle),
//!   20,000-point metrology-scale oracle (`<= 0.01 pm`), independent non-circular `ResidualStats`
//!   oracle on noisy Sterbenz-boundary data, `FixedAxisDirection` constraint, collinear error path,
//!   and D0 byte-exact repeatability.
//! - `CylinderLs` / `fit_cylinder`: exact 2,000-point `<= 0.01 pm` oracle, noisy fit, partial 120°
//!   high-aspect-ratio (`L/R = 20`) full geometry recovery, low-aspect two-ring Rule 9 global-search
//!   guard, exact & shifted `FixedRadius` constraints, and D0 repeatability.
//! - `vor::mz_circle2d` / `mz_circle2d_xy`: exact 4-point alternating circle, 256-point strict
//!   `2-2` oval ring (directly exercising the 2-2 edge-edge sweep-line hot loop!), 512-point
//!   3+3 planted-contact ring, local-perturbation optimality, and D0 repeatability.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use fid_fit::contract::{encode, Constraint, Fit, FitError, FitParams, FittedFeature, Method, PointsView};
use fid_fit::ls_cyl::{fit_cylinder, CylinderLs};
use fid_fit::ls_lin::PlaneLs;
use fid_fit::vor::{mz_circle2d, mz_circle2d_xy};

struct Rng(u64);
impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn signed(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0)) * 2.0 - 1.0
    }
}

fn orthonormal_basis(dir: [f64; 3]) -> ([f64; 3], [f64; 3], [f64; 3]) {
    let norm = |v: [f64; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let l = norm(dir);
    let n = [dir[0] / l, dir[1] / l, dir[2] / l];
    let ax = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let cross =
        |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let u0 = cross(n, ax);
    let ul = norm(u0);
    let u = [u0[0] / ul, u0[1] / ul, u0[2] / ul];
    let v = cross(n, u);
    (u, v, n)
}

/// Cancellation-free acute angle between two unit lines/normals (`atan2(|a x b|, |a . b|)`).
fn axis_angle_err(a: [f64; 3], b: [f64; 3]) -> f64 {
    let cr = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let sin_t = (cr[0] * cr[0] + cr[1] * cr[1] + cr[2] * cr[2]).sqrt();
    let cos_t = (a[0] * b[0] + a[1] * b[1] + a[2] * b[2]).abs();
    sin_t.atan2(cos_t)
}

#[test]
fn plane_ls_large_offset_noisy_tilted_and_d0_repeatability() {
    let (u, v, n_true) = orthonormal_basis([0.37, -0.81, 0.45]);
    // 1. Exact plane shifted 100,000 m from origin -> tests catastrophic cancellation resistance!
    let origin = [100_000.25, -75_000.5, 50_000.125];
    let mut rng = Rng(0x91A4_0001);
    let mut xyz = Vec::with_capacity(4_096 * 3);
    for _ in 0..4_096 {
        let a = rng.signed() * 0.25;
        let b = rng.signed() * 0.25;
        xyz.push(origin[0] + a * u[0] + b * v[0]);
        xyz.push(origin[1] + a * u[1] + b * v[1]);
        xyz.push(origin[2] + a * u[2] + b * v[2]);
    }
    let view = PointsView::new(&xyz, None).unwrap();
    let params = FitParams::new(Method::LeastSquares);
    let r1 = PlaneLs.fit(&view, &params, None).unwrap();
    let r2 = PlaneLs.fit(&view, &params, None).unwrap();
    assert_eq!(encode(&r1).unwrap(), encode(&r2).unwrap(), "PlaneLs must be D0 byte-identical");
    let FittedFeature::Plane { p, n } = r1.feature else { panic!("expected plane") };
    // At 1e5 m coordinates, f64 ULP is ~1.45e-11 m over 0.5 m span -> normal precision <= 1e-9 rad.
    let ang_shift = axis_angle_err(n, n_true);
    assert!(ang_shift < 1e-9, "100km shifted plane normal drifted: {ang_shift:e} rad");
    let max_res = r1.residuals.iter().map(|x| x.abs()).fold(0.0_f64, f64::max);
    assert!(max_res < 1e-10, "100km shifted plane max residual {max_res} m");
    let dp = [p[0] - origin[0], p[1] - origin[1], p[2] - origin[2]];
    let plane_off = (dp[0] * n_true[0] + dp[1] * n_true[1] + dp[2] * n_true[2]).abs();
    assert!(plane_off < 1e-10, "shifted plane offset {plane_off} m");

    // 2. Metrology-scale exact tilted plane (20,000 pts) -> <= 0.01 pm (1e-14 m) residual, offset & normal!
    let mut xyz_m = Vec::with_capacity(20_000 * 3);
    let orig_m = [0.125, -0.375, 0.25];
    for _ in 0..20_000 {
        let a = rng.signed() * 0.5;
        let b = rng.signed() * 0.5;
        xyz_m.push(orig_m[0] + a * u[0] + b * v[0]);
        xyz_m.push(orig_m[1] + a * u[1] + b * v[1]);
        xyz_m.push(orig_m[2] + a * u[2] + b * v[2]);
    }
    let vm = PointsView::new(&xyz_m, None).unwrap();
    let rm1 = PlaneLs.fit(&vm, &params, None).unwrap();
    let rm2 = PlaneLs.fit(&vm, &params, None).unwrap();
    assert_eq!(encode(&rm1).unwrap(), encode(&rm2).unwrap());
    let FittedFeature::Plane { p: pm, n: nm } = rm1.feature else { panic!("expected plane") };
    assert!(axis_angle_err(nm, n_true) <= 1e-14, "metrology plane normal err: {:e}", axis_angle_err(nm, n_true));
    let off_m =
        ((pm[0] - orig_m[0]) * n_true[0] + (pm[1] - orig_m[1]) * n_true[1] + (pm[2] - orig_m[2]) * n_true[2]).abs();
    assert!(off_m <= 1e-14, "metrology plane origin offset {off_m} m > 0.01 pm");
    // Independent residual recomputation from raw xyz_m (non-self-referential!).
    let mut indep_max_res = 0.0_f64;
    for chunk in xyz_m.as_chunks::<3>().0 {
        let r_indep = ((chunk[0] - pm[0]) * nm[0] + (chunk[1] - pm[1]) * nm[1] + (chunk[2] - pm[2]) * nm[2]).abs();
        indep_max_res = indep_max_res.max(r_indep);
    }
    assert!(indep_max_res <= 1e-14, "independent metrology plane residual {indep_max_res} m > 0.01 pm");

    // 3. Noisy tilted plane (independent non-circular ResidualStats oracle & Sterbenz boundaries!).
    let mut xyz_n = Vec::with_capacity(5_000 * 3);
    for i in 0..5_000 {
        let a = rng.signed() * 0.4;
        let b = rng.signed() * 0.4;
        let eps = if i % 7 == 0 { 1e-16 * rng.signed() } else { 20e-6 * rng.signed() };
        xyz_n.push(orig_m[0] + a * u[0] + b * v[0] + eps * n_true[0]);
        xyz_n.push(orig_m[1] + a * u[1] + b * v[1] + eps * n_true[1]);
        xyz_n.push(orig_m[2] + a * u[2] + b * v[2] + eps * n_true[2]);
    }
    let vn = PointsView::new(&xyz_n, None).unwrap();
    let rn = PlaneLs.fit(&vn, &params, None).unwrap();
    let nf = rn.residuals.len() as f64;
    let mean_ref = rn.residuals.iter().sum::<f64>() / nf;
    let rms_ref = (rn.residuals.iter().map(|r| r * r).sum::<f64>() / nf).sqrt();
    let std_ref = (rn.residuals.iter().map(|r| (r - mean_ref).powi(2)).sum::<f64>() / nf).sqrt();
    let min_ref = rn.residuals.iter().copied().fold(f64::INFINITY, f64::min);
    let max_ref = rn.residuals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    assert!((rn.stats.mean - mean_ref).abs() <= 1e-15, "stats.mean mismatch");
    assert!((rn.stats.rms - rms_ref).abs() <= 1e-15, "stats.rms mismatch");
    assert!((rn.stats.std_dev - std_ref).abs() <= 1e-15, "stats.std_dev mismatch");
    assert_eq!(rn.stats.min.to_bits(), min_ref.to_bits());
    assert_eq!(rn.stats.max.to_bits(), max_ref.to_bits());

    // 4. FixedAxisDirection constraint (exercises reduce_diag_sq / reduce_res_grad_fixed fast path!).
    let (_, _, n_fixed) = orthonormal_basis([0.55, -0.65, 0.52]);
    let mut fp_dir = FitParams::new(Method::LeastSquares);
    fp_dir.constraints.push(Constraint::FixedAxisDirection(n_fixed));
    let rf1 = PlaneLs.fit(&vn, &fp_dir, None).unwrap();
    let rf2 = PlaneLs.fit(&vn, &fp_dir, None).unwrap();
    assert_eq!(encode(&rf1).unwrap(), encode(&rf2).unwrap());
    let FittedFeature::Plane { p: pf, n: nf_out } = rf1.feature else { panic!("expected plane") };
    assert!(axis_angle_err(nf_out, n_fixed) <= 1e-14, "FixedAxisDirection normal drifted");
    let mut c_sum = [0.0; 3];
    for chunk in xyz_n.as_chunks::<3>().0 {
        c_sum[0] += chunk[0];
        c_sum[1] += chunk[1];
        c_sum[2] += chunk[2];
    }
    let centroid = c_sum.map(|s| s / 5_000.0);
    let off_c =
        ((pf[0] - centroid[0]) * nf_out[0] + (pf[1] - centroid[1]) * nf_out[1] + (pf[2] - centroid[2]) * nf_out[2])
            .abs();
    assert!(off_c <= 1e-14, "FixedAxisDirection plane does not pass through centroid: {off_c}");
    assert!(rf1.stats.mean.abs() <= 1e-14, "FixedAxisDirection residual mean non-zero: {}", rf1.stats.mean);

    // 5. Degenerate collinear points must fail cleanly (never panic).
    let col: Vec<f64> = (0..20).flat_map(|i| [i as f64 * 0.01, 0.0, 0.0]).collect();
    let vc = PointsView::new(&col, None).unwrap();
    assert!(matches!(PlaneLs.fit(&vc, &params, None), Err(FitError::Collinear { .. })));
}

struct CylSpec {
    n_pts: usize,
    origin: [f64; 3],
    axis: [f64; 3],
    radius: f64,
    length: f64,
    arc_rad: f64,
    noise_m: f64,
    seed: u64,
}

fn synth_cylinder(s: CylSpec) -> (Vec<f64>, [f64; 3]) {
    let (u, v, a) = orthonormal_basis(s.axis);
    let mut rng = Rng(s.seed);
    let mut xyz = Vec::with_capacity(s.n_pts * 3);
    for i in 0..s.n_pts {
        let th = (i as f64 / s.n_pts as f64) * s.arc_rad + 0.001 * rng.signed();
        let h = ((i % 37) as f64 / 36.0 - 0.5) * s.length;
        let r = s.radius + s.noise_m * rng.signed();
        let (ct, st) = (th.cos(), th.sin());
        xyz.push(s.origin[0] + h * a[0] + r * (ct * u[0] + st * v[0]));
        xyz.push(s.origin[1] + h * a[1] + r * (ct * u[1] + st * v[1]));
        xyz.push(s.origin[2] + h * a[2] + r * (ct * u[2] + st * v[2]));
    }
    (xyz, a)
}

fn perp_axis_offset(p: [f64; 3], orig: [f64; 3], axis: [f64; 3]) -> f64 {
    let dp = [p[0] - orig[0], p[1] - orig[1], p[2] - orig[2]];
    let proj = dp[0] * axis[0] + dp[1] * axis[1] + dp[2] * axis[2];
    ((dp[0] - proj * axis[0]).powi(2) + (dp[1] - proj * axis[1]).powi(2) + (dp[2] - proj * axis[2]).powi(2)).sqrt()
}

#[test]
fn cylinder_ls_exact_noisy_partial_arc_high_aspect_and_fixed_radius() {
    let orig = [0.042, -0.019, 0.073];
    // 1. Exact tilted cylinder (2,000 pts) -> <= 0.01 pm (1e-14 m) radius & axis precision + D0!
    let (xyz, a_true) = synth_cylinder(CylSpec {
        n_pts: 2_000,
        origin: orig,
        axis: [0.4, -0.5, 0.75],
        radius: 0.0125,
        length: 0.08,
        arc_rad: std::f64::consts::TAU,
        noise_m: 0.0,
        seed: 0xC1,
    });
    let view = PointsView::new(&xyz, None).unwrap();
    let params = FitParams::new(Method::LeastSquares);
    let f1 = fit_cylinder(&view, &params, Some(42)).unwrap();
    let f2 = fit_cylinder(&view, &params, Some(42)).unwrap();
    assert_eq!(encode(&f1.result).unwrap(), encode(&f2.result).unwrap(), "fit_cylinder must be D0 byte-identical");
    let FittedFeature::Cylinder { p, d: a, r } = f1.result.feature else { panic!("expected cylinder") };
    assert!((r - 0.0125).abs() <= 1e-14, "exact cylinder radius err: {}", (r - 0.0125).abs());
    let ang_err = axis_angle_err(a, a_true);
    assert!(ang_err <= 1e-13, "exact cylinder axis angle err: {ang_err} rad");
    let perp = perp_axis_offset(p, orig, a_true);
    assert!(perp <= 1e-14, "exact cylinder axis offset: {perp} m");

    // 2. Noisy cylinder (15 um noise -> exercises noisy LM convergence & multi-start stability!).
    let (xyz_n, a_n) = synth_cylinder(CylSpec {
        n_pts: 600,
        origin: orig,
        axis: [-0.3, 0.7, 0.6],
        radius: 0.02,
        length: 0.1,
        arc_rad: std::f64::consts::TAU,
        noise_m: 15e-6,
        seed: 0xC2,
    });
    let vn = PointsView::new(&xyz_n, None).unwrap();
    let fn1 = CylinderLs.fit(&vn, &params, Some(7)).unwrap();
    let fn2 = CylinderLs.fit(&vn, &params, Some(7)).unwrap();
    assert_eq!(encode(&fn1).unwrap(), encode(&fn2).unwrap());
    let FittedFeature::Cylinder { d: a, r, .. } = fn1.feature else { panic!("expected cylinder") };
    assert!((r - 0.02).abs() < 1e-5);
    assert!(axis_angle_err(a, a_n) < 1e-3);

    // 3. Partial 120-degree arc + high aspect ratio (L/R = 20) exact full-geometry recovery.
    let arc_orig = [0.01, 0.02, -0.03];
    let (xyz_arc, a_arc_true) = synth_cylinder(CylSpec {
        n_pts: 400,
        origin: arc_orig,
        axis: [0.2, 0.3, 0.9],
        radius: 0.01,
        length: 0.2,
        arc_rad: 2.094_395,
        noise_m: 0.0,
        seed: 0xC3,
    });
    let va = PointsView::new(&xyz_arc, None).unwrap();
    let fa = fit_cylinder(&va, &params, Some(9)).unwrap();
    let FittedFeature::Cylinder { p: p_arc, d: d_arc, r: r_arc } = fa.result.feature else {
        panic!("expected cylinder")
    };
    assert!((r_arc - 0.01).abs() <= 1e-12, "partial-arc cylinder radius err: {}", (r_arc - 0.01).abs());
    assert!(axis_angle_err(d_arc, a_arc_true) <= 1e-12, "partial-arc axis err");
    assert!(perp_axis_offset(p_arc, arc_orig, a_arc_true) <= 1e-12, "partial-arc axis offset");

    // 4. Low-aspect noisy two-ring cylinder (L = 12 mm < R = 25 mm): principal variance is radial,
    //    NOT axial, stressing Rule 9 global search recovery of the true cylinder axis!
    let (u2, v2, a2_true) = orthonormal_basis([0.45, 0.62, -0.64]);
    let mut rng2 = Rng(0xC4);
    let mut xyz_2r = Vec::with_capacity(120 * 3);
    for i in 0..120usize {
        let th = (i as f64 / 60.0) * std::f64::consts::TAU + 0.02 * rng2.signed();
        let h = if i < 60 { -0.006 } else { 0.006 };
        let rad = 0.025 + 8e-6 * rng2.signed();
        let (ct, st) = (th.cos(), th.sin());
        xyz_2r.push(orig[0] + h * a2_true[0] + rad * (ct * u2[0] + st * v2[0]));
        xyz_2r.push(orig[1] + h * a2_true[1] + rad * (ct * u2[1] + st * v2[1]));
        xyz_2r.push(orig[2] + h * a2_true[2] + rad * (ct * u2[2] + st * v2[2]));
    }
    let v2r = PointsView::new(&xyz_2r, None).unwrap();
    let f2r = fit_cylinder(&v2r, &params, Some(11)).unwrap();
    let FittedFeature::Cylinder { d: d2r, r: r2r, .. } = f2r.result.feature else { panic!("expected cylinder") };
    assert!((r2r - 0.025).abs() < 5e-5, "two-ring cylinder radius err: {}", (r2r - 0.025).abs());
    assert!(axis_angle_err(d2r, a2_true) < 5e-3, "two-ring cylinder axis err: {:e}", axis_angle_err(d2r, a2_true));

    // 5. FixedRadius constraints (exact radius AND shifted radius) must lock r bit-for-bit & recover axis!
    let mut fp_exact = FitParams::new(Method::LeastSquares);
    fp_exact.constraints.push(Constraint::FixedRadius(0.0125));
    let ff = fit_cylinder(&view, &fp_exact, Some(42)).unwrap();
    let FittedFeature::Cylinder { p: pf, d: df, r: r_fix } = ff.result.feature else { panic!("expected cylinder") };
    assert_eq!(r_fix.to_bits(), 0.0125_f64.to_bits());
    assert!(axis_angle_err(df, a_true) <= 1e-13, "FixedRadius(true) axis err");
    assert!(perp_axis_offset(pf, orig, a_true) <= 1e-14, "FixedRadius(true) axis offset");

    let mut fp_shift = FitParams::new(Method::LeastSquares);
    fp_shift.constraints.push(Constraint::FixedRadius(0.015));
    let fs = fit_cylinder(&view, &fp_shift, Some(42)).unwrap();
    let FittedFeature::Cylinder { d: ds, r: r_shift, .. } = fs.result.feature else { panic!("expected cylinder") };
    assert_eq!(r_shift.to_bits(), 0.015_f64.to_bits());
    assert!(axis_angle_err(ds, a_true) < 1e-3, "FixedRadius(shifted) axis drifted");

    // 6. Multigrid large-cloud (n >= 512) stationarity & fail-closed stress suite:
    //    (a) 2,000-pt noisy cylinder: verify local optimality against independent full-N perturbations.
    let (xyz_n2k, a_n2k) = synth_cylinder(CylSpec {
        n_pts: 2_000,
        origin: orig,
        axis: [0.31, -0.62, 0.72],
        radius: 0.025,
        length: 0.12,
        arc_rad: std::f64::consts::TAU,
        noise_m: 15e-6,
        seed: 0xC6,
    });
    let vn2k = PointsView::new(&xyz_n2k, None).unwrap();
    let fn2k_a = fit_cylinder(&vn2k, &params, Some(42)).unwrap();
    let fn2k_b = fit_cylinder(&vn2k, &params, Some(42)).unwrap();
    assert_eq!(encode(&fn2k_a.result).unwrap(), encode(&fn2k_b.result).unwrap());
    assert!(!fn2k_a.local_optimum_only && !fn2k_a.suspect_axis);
    let FittedFeature::Cylinder { p: pn, d: dn, r: rn } = fn2k_a.result.feature else { panic!("expected cylinder") };
    assert!((rn - 0.025).abs() < 1e-5);
    assert!(axis_angle_err(dn, a_n2k) < 1e-3);
    // Independent full-N objective stationarity check under 5-DOF perturbations.
    let full_sse = |p: [f64; 3], d: [f64; 3], r: f64| -> f64 {
        let dl = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let d = [d[0] / dl, d[1] / dl, d[2] / dl];
        xyz_n2k
            .as_chunks::<3>()
            .0
            .iter()
            .map(|q| {
                let w = [q[0] - p[0], q[1] - p[1], q[2] - p[2]];
                let t = w[0] * d[0] + w[1] * d[1] + w[2] * d[2];
                let perp = [w[0] - t * d[0], w[1] - t * d[1], w[2] - t * d[2]];
                let rho = (perp[0] * perp[0] + perp[1] * perp[1] + perp[2] * perp[2]).sqrt();
                (rho - r) * (rho - r)
            })
            .sum()
    };
    let sse0 = full_sse(pn, dn, rn);
    let (u_n, v_n, _) = orthonormal_basis(dn);
    for eps in [-1e-7, 1e-7] {
        assert!(full_sse(pn, dn, rn + eps) >= sse0 * (1.0 - 1e-12));
        assert!(
            full_sse([pn[0] + eps * u_n[0], pn[1] + eps * u_n[1], pn[2] + eps * u_n[2]], dn, rn)
                >= sse0 * (1.0 - 1e-12)
        );
        assert!(
            full_sse([pn[0] + eps * v_n[0], pn[1] + eps * v_n[1], pn[2] + eps * v_n[2]], dn, rn)
                >= sse0 * (1.0 - 1e-12)
        );
        assert!(
            full_sse(pn, [dn[0] + eps * u_n[0], dn[1] + eps * u_n[1], dn[2] + eps * u_n[2]], rn)
                >= sse0 * (1.0 - 1e-12)
        );
        assert!(
            full_sse(pn, [dn[0] + eps * v_n[0], dn[1] + eps * v_n[1], dn[2] + eps * v_n[2]], rn)
                >= sse0 * (1.0 - 1e-12)
        );
    }

    //    (b) 1,000-pt 45-degree short arc (ill-conditioned -> must fail closed from coarse and recover exact geometry).
    let (xyz_sa, a_sa) = synth_cylinder(CylSpec {
        n_pts: 1_000,
        origin: [0.01, -0.02, 0.03],
        axis: [0.25, 0.35, 0.9],
        radius: 0.015,
        length: 0.12,
        arc_rad: std::f64::consts::FRAC_PI_4,
        noise_m: 0.0,
        seed: 0xC7,
    });
    let vsa = PointsView::new(&xyz_sa, None).unwrap();
    let fsa = fit_cylinder(&vsa, &params, Some(13)).unwrap();
    let FittedFeature::Cylinder { d: dsa, r: rsa, .. } = fsa.result.feature else { panic!("expected cylinder") };
    assert!((rsa - 0.015).abs() <= 1e-11, "1000-pt 45-deg short arc radius err: {:e}", (rsa - 0.015).abs());
    assert!(axis_angle_err(dsa, a_sa) <= 1e-11, "1000-pt 45-deg short arc axis err: {:e}", axis_angle_err(dsa, a_sa));

    //    (c) 1,200-pt low-aspect two-ring noisy cylinder (L = 12 mm < R = 25 mm).
    let mut rng_2r_big = Rng(0xC8);
    let mut xyz_2r_big = Vec::with_capacity(1_200 * 3);
    for i in 0..1_200usize {
        let th = (i as f64 / 600.0) * std::f64::consts::TAU + 0.005 * rng_2r_big.signed();
        let h = if i < 600 { -0.006 } else { 0.006 };
        let rad = 0.025 + 8e-6 * rng_2r_big.signed();
        let (ct, st) = (th.cos(), th.sin());
        xyz_2r_big.push(orig[0] + h * a2_true[0] + rad * (ct * u2[0] + st * v2[0]));
        xyz_2r_big.push(orig[1] + h * a2_true[1] + rad * (ct * u2[1] + st * v2[1]));
        xyz_2r_big.push(orig[2] + h * a2_true[2] + rad * (ct * u2[2] + st * v2[2]));
    }
    let v2r_big = PointsView::new(&xyz_2r_big, None).unwrap();
    let f2r_big = fit_cylinder(&v2r_big, &params, Some(17)).unwrap();
    let FittedFeature::Cylinder { d: d2rb, r: r2rb, .. } = f2r_big.result.feature else { panic!("expected cylinder") };
    assert!((r2rb - 0.025).abs() < 2e-5, "1200-pt two-ring radius err: {:e}", (r2rb - 0.025).abs());
    assert!(axis_angle_err(d2rb, a2_true) < 2e-3, "1200-pt two-ring axis err: {:e}", axis_angle_err(d2rb, a2_true));

    //    (d) 1,500-pt cylinder with 1% localized radial outliers (+2 mm on points 0..15):
    //        full-N polish must converge to the exact full-N stationary point (`grad_norm` tiny).
    let (mut xyz_out, _) = synth_cylinder(CylSpec {
        n_pts: 1_500,
        origin: orig,
        axis: [0.5, -0.5, 0.7],
        radius: 0.02,
        length: 0.1,
        arc_rad: std::f64::consts::TAU,
        noise_m: 5e-6,
        seed: 0xC9,
    });
    for i in 0..15 {
        xyz_out[3 * i] += 0.002;
    }
    let v_out = PointsView::new(&xyz_out, None).unwrap();
    let f_out = fit_cylinder(&v_out, &params, Some(19)).unwrap();
    assert!(!f_out.local_optimum_only);
    assert!(
        f_out.result.diagnostics.grad_norm < 1e-8,
        "outlier-perturbed 1500-pt cylinder did not reach full-N stationarity: grad_norm={:e}",
        f_out.result.diagnostics.grad_norm
    );
}

#[test]
fn voronoi_mz_circle_analytical_optimality_and_d0_repeatability() {
    let eval_width = |pts: &[[f64; 2]], cx: f64, cy: f64| -> f64 {
        let (mut lo, mut hi) = (f64::INFINITY, 0.0_f64);
        for &[x, y] in pts {
            let d = ((x - cx) * (x - cx) + (y - cy) * (y - cy)).sqrt();
            lo = lo.min(d);
            hi = hi.max(d);
        }
        hi - lo
    };

    // 1. Analytical 4-point alternating inner/outer circle: exact center = (0.03, -0.02), width = 0.0002.
    let c_true = [0.03, -0.02];
    let r_in = 0.010;
    let r_out = 0.0102;
    let four = [
        [c_true[0] + r_out, c_true[1]],
        [c_true[0], c_true[1] + r_in],
        [c_true[0] - r_out, c_true[1]],
        [c_true[0], c_true[1] - r_in],
    ];
    let mz4 = mz_circle2d_xy(&four).unwrap();
    assert!((mz4.center[0] - c_true[0]).abs() <= 1e-14);
    assert!((mz4.center[1] - c_true[1]).abs() <= 1e-14);
    assert!((mz4.width - (r_out - r_in)).abs() <= 1e-14);

    // 2. 256-point strict 2-2 oval ring (r(theta) = R0 + amp*cos(2*theta)):
    //    Unique MZ center is `oval_c` with strictly 2 outer contacts (0°, 180°) and 2 inner contacts
    //    (90°, 270°) — forces the 2-2 Voronoi edge-edge sweep-line hot loop to find the global optimum!
    let oval_c = [-0.0185, 0.0275];
    let oval_r0 = 0.020;
    let oval_amp = 40e-6;
    let n_oval = 256usize;
    let mut oval_xy = Vec::with_capacity(n_oval);
    for i in 0..n_oval {
        let th = (i as f64 / n_oval as f64) * std::f64::consts::TAU;
        let r = oval_r0 + oval_amp * (2.0 * th).cos();
        oval_xy.push([oval_c[0] + r * th.cos(), oval_c[1] + r * th.sin()]);
    }
    let mo1 = mz_circle2d_xy(&oval_xy).unwrap();
    let mo2 = mz_circle2d_xy(&oval_xy).unwrap();
    assert_eq!(mo1.center[0].to_bits(), mo2.center[0].to_bits());
    assert_eq!(mo1.center[1].to_bits(), mo2.center[1].to_bits());
    assert_eq!(mo1.width.to_bits(), mo2.width.to_bits());
    assert!((mo1.center[0] - oval_c[0]).abs() <= 1e-14, "2-2 oval center x drift");
    assert!((mo1.center[1] - oval_c[1]).abs() <= 1e-14, "2-2 oval center y drift");
    assert!(
        (mo1.width - 2.0 * oval_amp).abs() <= 1e-14,
        "2-2 oval width drift: {}",
        (mo1.width - 2.0 * oval_amp).abs()
    );
    assert!((eval_width(&oval_xy, mo1.center[0], mo1.center[1]) - mo1.width).abs() <= 1e-14);
    for k in 0..8 {
        let ang = (k as f64) * std::f64::consts::FRAC_PI_4;
        for step in [1e-9, 1e-6, 1e-4] {
            let w_pert = eval_width(&oval_xy, mo1.center[0] + step * ang.cos(), mo1.center[1] + step * ang.sin());
            assert!(w_pert + 1e-14 >= mo1.width, "2-2 oval perturbed center beat MZ width: {w_pert} < {}", mo1.width);
        }
    }

    // 3. 512-point planted-contact roundness ring (3 outer + 3 inner contacts, width = 50 um exactly).
    let mut rng = Rng(0x6D70_0512);
    let center = [0.0375, -0.0235];
    let r_mid = 0.015;
    let half_w = 25e-6;
    let n = 512usize;
    let mut pts_xy = Vec::with_capacity(n);
    let mut pts_xyz = Vec::with_capacity(n * 3);
    for i in 0..n {
        let th = (i as f64 / n as f64) * std::f64::consts::TAU;
        let dr = match i {
            0 | 171 | 341 => half_w,
            85 | 256 | 427 => -half_w,
            _ => half_w * 0.85 * rng.signed(),
        };
        let x = center[0] + (r_mid + dr) * th.cos();
        let y = center[1] + (r_mid + dr) * th.sin();
        pts_xy.push([x, y]);
        pts_xyz.extend_from_slice(&[x, y, 0.0]);
    }
    let view = PointsView::new(&pts_xyz, None).unwrap();
    let m1 = mz_circle2d(&view).unwrap();
    let m2 = mz_circle2d_xy(&pts_xy).unwrap();
    assert_eq!(m1.center[0].to_bits(), m2.center[0].to_bits());
    assert_eq!(m1.center[1].to_bits(), m2.center[1].to_bits());
    assert_eq!(m1.width.to_bits(), m2.width.to_bits());
    assert!((m1.center[0] - center[0]).abs() <= 1e-14, "MZ center x drift");
    assert!((m1.center[1] - center[1]).abs() <= 1e-14, "MZ center y drift");
    assert!((m1.width - 50e-6).abs() <= 1e-14, "MZ width drift: {}", (m1.width - 50e-6).abs());

    // Local optimality check: perturbing center in 8 directions cannot strictly shrink annular width.
    assert!((eval_width(&pts_xy, m1.center[0], m1.center[1]) - m1.width).abs() <= 1e-14);
    for k in 0..8 {
        let ang = (k as f64) * std::f64::consts::FRAC_PI_4;
        for step in [1e-9, 1e-6, 1e-4] {
            let w_pert = eval_width(&pts_xy, m1.center[0] + step * ang.cos(), m1.center[1] + step * ang.sin());
            assert!(w_pert + 1e-14 >= m1.width, "perturbed center beat MZ width: {w_pert} < {}", m1.width);
        }
    }
}
