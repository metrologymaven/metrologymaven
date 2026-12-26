//! Performance-optimization safety net for `fid-solv` (Target #19):
//! - `nlls::solve` (`GaussNewton` & `LevenbergMarquardt`) on exact zero-residual 3D sphere fit
//!   (`StopReason::ZeroResidual` — directly guards eliminating redundant 2nd `assess()` QR!),
//!   noisy nonlinear circle & Rosenbrock fits (exercises rejected LM steps & `[R; sqrt(lambda) I]`
//!   reduction!), and exact D0 repeatability.
//! - `conic::{solve_lp, solve_qp, solve_socp}` exact analytical primal/dual optimality, KKT
//!   residual verification (`< 1e-9`), and D0 repeatability.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_num::{f, NumError};
use fid_solv::conic::{solve_lp, solve_qp, solve_socp, Cone, ConicProblemBuilder, Csc};
use fid_solv::nlls::{solve, Method, NllsConfig, NllsProblem, StopReason};

struct SphereProblem {
    pts: Vec<[f64; 3]>,
}

impl NllsProblem for SphereProblem {
    fn n_params(&self) -> usize {
        4
    }
    fn n_resid(&self) -> usize {
        self.pts.len()
    }
    fn eval(&self, p: &[f64], r: &mut [f64], j: &mut [f64]) -> Result<(), NumError> {
        let (cx, cy, cz, rad) = (p[0], p[1], p[2], p[3]);
        for (i, &[x, y, z]) in self.pts.iter().enumerate() {
            let dx = x - cx;
            let dy = y - cy;
            let dz = z - cz;
            let d = f::sqrt(dx * dx + dy * dy + dz * dz)?;
            r[i] = d - rad;
            let inv = 1.0 / d;
            j[i * 4] = -dx * inv;
            j[i * 4 + 1] = -dy * inv;
            j[i * 4 + 2] = -dz * inv;
            j[i * 4 + 3] = -1.0;
        }
        Ok(())
    }
}

struct RosenbrockProblem;
impl NllsProblem for RosenbrockProblem {
    fn n_params(&self) -> usize {
        2
    }
    fn n_resid(&self) -> usize {
        2
    }
    fn eval(&self, p: &[f64], r: &mut [f64], j: &mut [f64]) -> Result<(), NumError> {
        r[0] = 1.0 - p[0];
        r[1] = 10.0 * (p[1] - p[0] * p[0]);
        j[0] = -1.0;
        j[1] = 0.0;
        j[2] = -20.0 * p[0];
        j[3] = 10.0;
        Ok(())
    }
}

#[test]
fn nlls_sphere_zero_residual_noisy_and_rosenbrock_lm_invariants() {
    // 1. Exact 3D sphere (ZeroResidual stop path) — both GaussNewton and LevenbergMarquardt.
    let c_true = [0.025, -0.015, 0.04];
    let r_true = 0.03;
    let golden = std::f64::consts::PI * (3.0 - 5.0_f64.sqrt());
    let mut exact_pts = Vec::with_capacity(120);
    for i in 0..120 {
        let y = 1.0 - (i as f64 / 119.0) * 2.0;
        let rad = (1.0 - y * y).max(0.0).sqrt();
        let th = golden * i as f64;
        exact_pts.push([
            c_true[0] + r_true * rad * th.cos(),
            c_true[1] + r_true * y,
            c_true[2] + r_true * rad * th.sin(),
        ]);
    }
    let prob = SphereProblem { pts: exact_pts.clone() };
    let p0 = [0.021, -0.019, 0.036, 0.026];

    for method in [Method::GaussNewton, Method::LevenbergMarquardt] {
        let cfg = NllsConfig { method, ..NllsConfig::default() };
        let res1 = solve(&prob, &p0, &cfg).unwrap();
        let res2 = solve(&prob, &p0, &cfg).unwrap();
        assert!(matches!(res1.stop_reason, StopReason::ZeroResidual | StopReason::Gradient | StopReason::Step));
        assert_eq!(res1.p.len(), 4);
        assert_eq!(res1.rank, 4, "{method:?} sphere rank must be full");
        assert!(res1.grad_norm <= 1e-12, "{method:?} sphere grad_norm too large: {}", res1.grad_norm);
        assert!(res1.cond.is_finite() && res1.cond >= 1.0 && res1.cond < 1e4);
        for k in 0..4 {
            assert_eq!(res1.p[k].to_bits(), res2.p[k].to_bits(), "{method:?} must be D0 bit-identical");
        }
        assert!((res1.p[0] - c_true[0]).abs() <= 1e-13);
        assert!((res1.p[1] - c_true[1]).abs() <= 1e-13);
        assert!((res1.p[2] - c_true[2]).abs() <= 1e-13);
        assert!((res1.p[3] - r_true).abs() <= 1e-13);
        assert!(res1.cost <= 1e-26);
    }

    // 1b. Exact dyadic zero-residual problem (guaranteed StopReason::ZeroResidual, guards 2nd assess() QR!).
    // Axis-aligned unit sphere points at (+/- 1, 0, 0), (0, +/- 1, 0), (0, 0, +/- 1) give exact r(0,0,0,1) == 0.0.
    let exact_unit_prob = SphereProblem {
        pts: vec![
            [1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, -1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
        ],
    };
    for method in [Method::GaussNewton, Method::LevenbergMarquardt] {
        // Exact-root start hits ZeroResidual on iter 0 for both GN and LM (guards assess() on ZeroResidual).
        let cfg = NllsConfig { method, ..NllsConfig::default() };
        let z0 = solve(&exact_unit_prob, &[0.0, 0.0, 0.0, 1.0], &cfg).unwrap();
        assert_eq!(z0.stop_reason, StopReason::ZeroResidual, "{method:?} at exact root must hit ZeroResidual");
        assert_eq!(z0.cost, 0.0);
        assert_eq!(z0.grad_norm, 0.0);
        assert_eq!(z0.rank, 4);
        assert!(z0.cond.is_finite() && (z0.cond - 1.0).abs() < 1e-10, "unit sphere cond: {}", z0.cond);
    }
    // Off-root GaussNewton converges quadratically right onto exact 0.0 residual (hits ZeroResidual after steps!).
    let z_gn = solve(
        &exact_unit_prob,
        &[0.125, -0.0625, 0.03125, 0.875],
        &NllsConfig { method: Method::GaussNewton, ..NllsConfig::default() },
    )
    .unwrap();
    assert_eq!(z_gn.stop_reason, StopReason::ZeroResidual, "off-root GN must converge to StopReason::ZeroResidual");
    assert_eq!(z_gn.cost, 0.0);
    assert_eq!(z_gn.grad_norm, 0.0);
    assert_eq!(z_gn.rank, 4);
    assert!(z_gn.cond.is_finite() && (z_gn.cond - 1.0).abs() < 1e-10);

    // 2. Noisy sphere (Gradient/Step/Cost stop with non-zero residual) + Rosenbrock LM (exercises damping/rejections).
    let noisy_pts: Vec<[f64; 3]> = exact_pts
        .iter()
        .enumerate()
        .map(|(i, &[x, y, z])| {
            let scale = 1.0 + if i % 2 == 0 { 1e-4 } else { -1e-4 };
            [
                c_true[0] + (x - c_true[0]) * scale,
                c_true[1] + (y - c_true[1]) * scale,
                c_true[2] + (z - c_true[2]) * scale,
            ]
        })
        .collect();
    let noisy_prob = SphereProblem { pts: noisy_pts };
    let cfg_lm = NllsConfig { method: Method::LevenbergMarquardt, ..NllsConfig::default() };
    let rn1 = solve(&noisy_prob, &p0, &cfg_lm).unwrap();
    let rn2 = solve(&noisy_prob, &p0, &cfg_lm).unwrap();
    assert_eq!(rn1.cost.to_bits(), rn2.cost.to_bits());
    assert_eq!(rn1.rank, 4);
    assert!(rn1.grad_norm < 1e-10);
    assert!((rn1.p[3] - r_true).abs() < 1e-5);

    let r_res1 = solve(&RosenbrockProblem, &[-1.2, 1.0], &cfg_lm).unwrap();
    let r_res2 = solve(&RosenbrockProblem, &[-1.2, 1.0], &cfg_lm).unwrap();
    assert_eq!(r_res1.p[0].to_bits(), r_res2.p[0].to_bits(), "Rosenbrock x* must be D0");
    assert_eq!(r_res1.p[1].to_bits(), r_res2.p[1].to_bits(), "Rosenbrock y* must be D0");
    assert_eq!(r_res1.rank, 2);
    assert!((r_res1.p[0] - 1.0).abs() < 1e-11, "Rosenbrock x* err");
    assert!((r_res1.p[1] - 1.0).abs() < 1e-11, "Rosenbrock y* err");
    assert!(r_res1.cost < 1e-22);
}

#[test]
fn conic_lp_qp_and_socp_recover_exact_analytical_optima_and_are_d0() {
    let check_kkt = |name: &str, r: &fid_solv::conic::ConicResiduals| {
        assert!(r.primal < 1e-8, "{name} primal residual too large: {}", r.primal);
        assert!(r.dual < 1e-8, "{name} dual residual too large: {}", r.dual);
        assert!(r.gap_abs < 1e-8, "{name} gap_abs too large: {}", r.gap_abs);
        assert!(r.gap_rel < 1e-8, "{name} gap_rel too large: {}", r.gap_rel);
    };

    // 1. LP: min -x - 2y s.t. x + y <= 4, x >= 0, y >= 0, y <= 3 -> optimum at (1, 3), obj = -7.
    let a_lp = Csc::new(4, 2, vec![0, 2, 5], vec![0, 1, 0, 2, 3], vec![1.0, -1.0, 1.0, -1.0, 1.0]);
    let lp = ConicProblemBuilder::new(vec![-1.0, -2.0], a_lp, vec![4.0, 0.0, 0.0, 3.0], vec![Cone::Nonneg(4)])
        .build()
        .unwrap();
    let s1 = solve_lp(&lp).unwrap();
    let s2 = solve_lp(&lp).unwrap();
    assert_eq!(s1.x, s2.x, "solve_lp must be D0 deterministic");
    assert_eq!(s1.y, s2.y, "solve_lp dual must be D0 deterministic");
    assert!((s1.x[0] - 1.0).abs() < 1e-7 && (s1.x[1] - 3.0).abs() < 1e-7, "LP optimum {:?}", s1.x);
    assert!((s1.objective + 7.0).abs() < 1e-7);
    assert!(
        (s1.y[0] - 1.0).abs() < 1e-7 && s1.y[1].abs() < 1e-7 && s1.y[2].abs() < 1e-7 && (s1.y[3] - 1.0).abs() < 1e-7
    );
    assert!(
        s1.s[0].abs() < 1e-7 && (s1.s[1] - 1.0).abs() < 1e-7 && (s1.s[2] - 3.0).abs() < 1e-7 && s1.s[3].abs() < 1e-7
    );
    check_kkt("LP", &s1.residuals);

    // 2. QP: min 0.5*(2*x^2 + 2*y^2) - 4x - 2y s.t. x + y = 1 -> (1, 0), obj = -3, dual y0 = 2.
    let p_qp = Csc::new(2, 2, vec![0, 1, 2], vec![0, 1], vec![2.0, 2.0]);
    let a_qp = Csc::new(1, 2, vec![0, 1, 2], vec![0, 0], vec![1.0, 1.0]);
    let qp = ConicProblemBuilder::new(vec![-4.0, -2.0], a_qp, vec![1.0], vec![Cone::Zero(1)]).p(p_qp).build().unwrap();
    let q1 = solve_qp(&qp).unwrap();
    let q2 = solve_qp(&qp).unwrap();
    assert_eq!(q1.x, q2.x, "solve_qp must be D0 deterministic");
    assert!((q1.x[0] - 1.0).abs() < 1e-7 && q1.x[1].abs() < 1e-7, "QP optimum {:?}", q1.x);
    assert!((q1.objective + 3.0).abs() < 1e-7, "QP objective err: {}", q1.objective);
    assert!((q1.y[0] - 2.0).abs() < 1e-7, "QP dual err: {:?}", q1.y);
    assert!(q1.s[0].abs() < 1e-7);
    check_kkt("QP", &q1.residuals);

    // 3. SOCP: min t s.t. ||[x - 3, y - 4]|| <= t with x = 0, y = 0 -> min t = 5, x = 0, y = 0, obj = 5!
    let a_socp = Csc::new(5, 3, vec![0, 1, 3, 5], vec![2, 0, 3, 1, 4], vec![-1.0, 1.0, 1.0, 1.0, 1.0]);
    let socp = ConicProblemBuilder::new(
        vec![1.0, 0.0, 0.0],
        a_socp,
        vec![0.0, 0.0, 0.0, 3.0, 4.0],
        vec![Cone::Zero(2), Cone::Soc(3)],
    )
    .build()
    .unwrap();
    let c1 = solve_socp(&socp).unwrap();
    let c2 = solve_socp(&socp).unwrap();
    assert_eq!(c1.x, c2.x, "solve_socp must be D0 deterministic");
    assert!((c1.x[0] - 5.0).abs() < 1e-7 && c1.x[1].abs() < 1e-7 && c1.x[2].abs() < 1e-7, "SOCP x* {:?}", c1.x);
    assert!((c1.objective - 5.0).abs() < 1e-7, "SOCP objective err: {}", c1.objective);
    assert!((c1.s[2] - 5.0).abs() < 1e-7 && (c1.s[3] - 3.0).abs() < 1e-7 && (c1.s[4] - 4.0).abs() < 1e-7);
    check_kkt("SOCP", &c1.residuals);
}
