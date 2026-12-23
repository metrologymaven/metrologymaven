//! Performance-optimization safety net for `fid-geo-nurbs` (Target #15):
//! - Rational NURBS quarter-circle & polynomial cubic B-spline curve `eval(order = 2)` exact
//!   position, 1st derivative, 2nd derivative (verified analytically AND via central finite differences)
//! - Bicubic polynomial & rational NURBS patch `eval(order = 2)` exact derivatives & surface normal
//! - `invert_curve` & `invert_surface` global closest-point orthogonality (`dot(p - q, dp) == 0`),
//!   exact analytical circle recovery (`<= 1e-12 m`), multi-patch surface round-trip, and D0 repeatability.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_geo_nurbs::{
    invert_curve, invert_surface, Curve, NurbsCurve, NurbsCurveParts, NurbsSurface, NurbsSurfaceParts, Status, Surface,
};

fn rational_quarter_circle(radius: f64) -> NurbsCurve {
    let w = std::f64::consts::FRAC_1_SQRT_2;
    NurbsCurve::new(NurbsCurveParts {
        degree: 2,
        knots: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
        ctrl: vec![[radius, 0.0, 0.0], [radius, radius, 0.0], [0.0, radius, 0.0]],
        weights: Some(vec![1.0, w, 1.0]),
        periodic: false,
    })
    .unwrap()
}

fn cubic_bspline_curve() -> NurbsCurve {
    NurbsCurve::new(NurbsCurveParts {
        degree: 3,
        knots: vec![0.0, 0.0, 0.0, 0.0, 0.35, 0.7, 1.0, 1.0, 1.0, 1.0],
        ctrl: vec![
            [0.0, 0.0, 0.0],
            [0.02, 0.03, 0.01],
            [0.05, 0.01, 0.04],
            [0.08, 0.05, 0.02],
            [0.11, 0.02, -0.01],
            [0.14, 0.04, 0.03],
        ],
        weights: None,
        periodic: false,
    })
    .unwrap()
}

fn bicubic_saddle_surface() -> NurbsSurface {
    let n_u = 5usize;
    let n_v = 5usize;
    let mut ctrl = Vec::with_capacity(n_u * n_v);
    for iu in 0..n_u {
        let u = (iu as f64) * 0.025;
        for iv in 0..n_v {
            let v = (iv as f64) * 0.025;
            let z = 0.4 * ((u - 0.05) * (u - 0.05) - (v - 0.05) * (v - 0.05)) + 0.005 * (u * 30.0).sin();
            ctrl.push([u, v, z]);
        }
    }
    NurbsSurface::new(NurbsSurfaceParts {
        degree_u: 3,
        degree_v: 3,
        knots_u: vec![0.0, 0.0, 0.0, 0.0, 0.5, 1.0, 1.0, 1.0, 1.0],
        knots_v: vec![0.0, 0.0, 0.0, 0.0, 0.5, 1.0, 1.0, 1.0, 1.0],
        n_u,
        n_v,
        ctrl,
        weights: None,
        periodic_u: false,
        periodic_v: false,
    })
    .unwrap()
}

#[test]
fn nurbs_curve_and_surface_eval_match_analytical_and_finite_differences() {
    let r = 0.05;
    let arc = rational_quarter_circle(r);
    let h = 1e-6;
    for i in 1..40 {
        let t = i as f64 / 40.0;
        let d = arc.eval(t, 2).unwrap();
        let d_repeat = arc.eval(t, 2).unwrap();
        assert_eq!(d.p, d_repeat.p);
        assert_eq!(d.d1, d_repeat.d1);
        assert_eq!(d.d2, d_repeat.d2);

        // Exact circle radius & perpendicularity of position and tangent.
        let rad = (d.p[0] * d.p[0] + d.p[1] * d.p[1]).sqrt();
        assert!((rad - r).abs() <= 1e-14, "rational circle radius drift at t={t}: {}", (rad - r).abs());
        let d1 = d.d1.unwrap();
        let d2 = d.d2.unwrap();
        let pdot = d.p[0] * d1[0] + d.p[1] * d1[1];
        assert!(pdot.abs() <= 1e-14, "tangent not orthogonal to radius: {pdot}");

        // Central finite-difference verification of d1 & d2.
        let dp = arc.eval(t + h, 1).unwrap();
        let dm = arc.eval(t - h, 1).unwrap();
        for k in 0..3 {
            let fd1 = (dp.p[k] - dm.p[k]) / (2.0 * h);
            let fd2 = (dp.d1.unwrap()[k] - dm.d1.unwrap()[k]) / (2.0 * h);
            assert!((d1[k] - fd1).abs() < 1e-9, "curve d1 mismatch on axis {k}");
            assert!((d2[k] - fd2).abs() < 1e-7, "curve d2 mismatch on axis {k}");
        }
    }

    // Polynomial cubic curve & bicubic surface derivative verification.
    // Sample strictly inside knot spans (avoiding exact internal knots 0.35, 0.70 where d3 jumps
    // and central diff of d1 degrades from O(h^2) to O(h)).
    let c = cubic_bspline_curve();
    for i in 0..20 {
        let t = (i as f64 + 0.37) / 20.0;
        let d = c.eval(t, 2).unwrap();
        let dp = c.eval(t + h, 1).unwrap();
        let dm = c.eval(t - h, 1).unwrap();
        for k in 0..3 {
            let fd1 = (dp.p[k] - dm.p[k]) / (2.0 * h);
            let fd2 = (dp.d1.unwrap()[k] - dm.d1.unwrap()[k]) / (2.0 * h);
            assert!((d.d1.unwrap()[k] - fd1).abs() < 1e-9);
            assert!((d.d2.unwrap()[k] - fd2).abs() < 1e-7);
        }
    }

    // Polynomial bicubic surface derivative verification (strictly inside knot spans, avoiding u/v = 0.5).
    let s = bicubic_saddle_surface();
    for iu in 0..7 {
        for iv in 0..7 {
            let u = (iu as f64 + 0.31) / 7.0;
            let v = (iv as f64 + 0.31) / 7.0;
            let d = s.eval(u, v, 2).unwrap();
            let d_rep = s.eval(u, v, 2).unwrap();
            assert_eq!(d.p, d_rep.p);
            assert_eq!(d.su, d_rep.su);
            assert_eq!(d.sv, d_rep.sv);
            let dup = s.eval(u + h, v, 1).unwrap();
            let dum = s.eval(u - h, v, 1).unwrap();
            let dvp = s.eval(u, v + h, 1).unwrap();
            let dvm = s.eval(u, v - h, 1).unwrap();
            for k in 0..3 {
                assert!((d.su.unwrap()[k] - (dup.p[k] - dum.p[k]) / (2.0 * h)).abs() < 1e-9);
                assert!((d.sv.unwrap()[k] - (dvp.p[k] - dvm.p[k]) / (2.0 * h)).abs() < 1e-9);
                assert!((d.suu.unwrap()[k] - (dup.su.unwrap()[k] - dum.su.unwrap()[k]) / (2.0 * h)).abs() < 1e-7);
                assert!((d.svv.unwrap()[k] - (dvp.sv.unwrap()[k] - dvm.sv.unwrap()[k]) / (2.0 * h)).abs() < 1e-7);
                assert!((d.suv.unwrap()[k] - (dup.sv.unwrap()[k] - dum.sv.unwrap()[k]) / (2.0 * h)).abs() < 1e-7);
            }
            // Verify Surface::normal matches normalized S_u x S_v.
            let n = s.normal(u, v).unwrap().unwrap();
            let su = d.su.unwrap();
            let sv = d.sv.unwrap();
            let cr = [su[1] * sv[2] - su[2] * sv[1], su[2] * sv[0] - su[0] * sv[2], su[0] * sv[1] - su[1] * sv[0]];
            let cl = (cr[0] * cr[0] + cr[1] * cr[1] + cr[2] * cr[2]).sqrt();
            for k in 0..3 {
                assert!((n[k] - cr[k] / cl).abs() <= 1e-14, "saddle Surface::normal mismatch on axis {k}");
            }
        }
    }

    // Rational NURBS surface (quarter-torus patch, non-unit weights in BOTH u and v -> exercises quotient_surface!).
    let r_maj = 0.08_f64;
    let r_min = 0.02_f64;
    let w = std::f64::consts::FRAC_1_SQRT_2;
    let wu = [1.0, w, 1.0];
    let wv = [1.0, w, 1.0];
    let cx = [1.0, 1.0, 0.0];
    let cy = [0.0, 1.0, 1.0];
    let rho_c = [r_maj + r_min, r_maj + r_min, r_maj];
    let z_c = [0.0, r_min, r_min];
    let mut ctrl_t = Vec::with_capacity(9);
    let mut weights_t = Vec::with_capacity(9);
    for iu in 0..3 {
        for iv in 0..3 {
            ctrl_t.push([rho_c[iv] * cx[iu], rho_c[iv] * cy[iu], z_c[iv]]);
            weights_t.push(wu[iu] * wv[iv]);
        }
    }
    let torus = NurbsSurface::new(NurbsSurfaceParts {
        degree_u: 2,
        degree_v: 2,
        knots_u: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
        knots_v: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
        n_u: 3,
        n_v: 3,
        ctrl: ctrl_t,
        weights: Some(weights_t),
        periodic_u: false,
        periodic_v: false,
    })
    .unwrap();
    for iu in 1..6 {
        for iv in 1..6 {
            let u = iu as f64 / 6.0;
            let v = iv as f64 / 6.0;
            let d = torus.eval(u, v, 2).unwrap();
            let d_rep = torus.eval(u, v, 2).unwrap();
            assert_eq!(d.p, d_rep.p);
            assert_eq!(d.suu, d_rep.suu);
            // Exact torus implicit equation: (sqrt(x^2 + y^2) - R)^2 + z^2 == r^2!
            let rho = (d.p[0] * d.p[0] + d.p[1] * d.p[1]).sqrt();
            let r_eval = ((rho - r_maj).powi(2) + d.p[2] * d.p[2]).sqrt();
            assert!((r_eval - r_min).abs() <= 1e-14, "rational torus implicit err: {}", (r_eval - r_min).abs());
            // Exact analytical unit normal vs Surface::normal!
            let n_ana =
                [(rho - r_maj) / r_min * (d.p[0] / rho), (rho - r_maj) / r_min * (d.p[1] / rho), d.p[2] / r_min];
            let n_got = torus.normal(u, v).unwrap().unwrap();
            let dot_n = (n_got[0] * n_ana[0] + n_got[1] * n_ana[1] + n_got[2] * n_ana[2]).abs();
            assert!((1.0 - dot_n).abs() <= 1e-14);
            let cr_n = [
                n_got[1] * n_ana[2] - n_got[2] * n_ana[1],
                n_got[2] * n_ana[0] - n_got[0] * n_ana[2],
                n_got[0] * n_ana[1] - n_got[1] * n_ana[0],
            ];
            let ang = (cr_n[0] * cr_n[0] + cr_n[1] * cr_n[1] + cr_n[2] * cr_n[2]).sqrt().atan2(dot_n);
            assert!(ang <= 1e-13, "rational torus normal angle err: {ang}");
            // Central FD verification of rational su, sv, suu, suv, svv.
            let dup = torus.eval(u + h, v, 1).unwrap();
            let dum = torus.eval(u - h, v, 1).unwrap();
            let dvp = torus.eval(u, v + h, 1).unwrap();
            let dvm = torus.eval(u, v - h, 1).unwrap();
            for k in 0..3 {
                assert!((d.su.unwrap()[k] - (dup.p[k] - dum.p[k]) / (2.0 * h)).abs() < 1e-9);
                assert!((d.sv.unwrap()[k] - (dvp.p[k] - dvm.p[k]) / (2.0 * h)).abs() < 1e-9);
                assert!((d.suu.unwrap()[k] - (dup.su.unwrap()[k] - dum.su.unwrap()[k]) / (2.0 * h)).abs() < 1e-7);
                assert!((d.svv.unwrap()[k] - (dvp.sv.unwrap()[k] - dvm.sv.unwrap()[k]) / (2.0 * h)).abs() < 1e-7);
                assert!((d.suv.unwrap()[k] - (dup.sv.unwrap()[k] - dum.sv.unwrap()[k]) / (2.0 * h)).abs() < 1e-7);
            }
        }
    }
}

#[test]
fn nurbs_curve_and_surface_inversion_exact_orthogonality_and_d0() {
    // 1. Rational circle analytical inversion: query at angle theta, radius r + offset -> exact foot at r!
    let r = 0.05;
    let arc = rational_quarter_circle(r);
    for k in 1..15 {
        let th = (k as f64 / 16.0) * std::f64::consts::FRAC_PI_2;
        let off = if k % 2 == 0 { 0.008 } else { -0.006 };
        let q = [(r + off) * th.cos(), (r + off) * th.sin(), 0.003];
        let inv1 = invert_curve(&arc, q).unwrap();
        let inv2 = invert_curve(&arc, q).unwrap();
        assert_eq!(inv1.status, Status::Certified { tie: false });
        assert_eq!(inv1.t.to_bits(), inv2.t.to_bits(), "invert_curve must be D0 bit-identical");
        let foot = [r * th.cos(), r * th.sin(), 0.0];
        let ferr =
            ((inv1.foot[0] - foot[0]).powi(2) + (inv1.foot[1] - foot[1]).powi(2) + (inv1.foot[2] - foot[2]).powi(2))
                .sqrt();
        assert!(ferr <= 1e-12, "circle invert foot error {ferr} m");
        let exp_d = (off * off + 0.003 * 0.003).sqrt();
        assert!((inv1.distance - exp_d).abs() <= 1e-12);
    }

    // 2. Multi-span cubic B-spline curve round-trip along normal offset (strict parameter, distance & D0 checks).
    let c = cubic_bspline_curve();
    for k in 1..10 {
        let t0 = k as f64 / 10.0;
        let d = c.eval(t0, 1).unwrap();
        let tan = d.d1.unwrap();
        let tlen = (tan[0] * tan[0] + tan[1] * tan[1] + tan[2] * tan[2]).sqrt();
        // Construct vector orthogonal to tangent via cross with [0, 0, 1].
        let orth = [-tan[1] / tlen, tan[0] / tlen, 0.0];
        let olen = (orth[0] * orth[0] + orth[1] * orth[1]).sqrt();
        let q = [d.p[0] + 0.002 * orth[0] / olen, d.p[1] + 0.002 * orth[1] / olen, d.p[2]];
        let inv1 = invert_curve(&c, q).unwrap();
        let inv2 = invert_curve(&c, q).unwrap();
        assert_eq!(inv1.status, Status::Certified { tie: false });
        assert_eq!(inv1.t.to_bits(), inv2.t.to_bits(), "cubic B-spline invert_curve must be D0");
        assert!((inv1.t - t0).abs() < 1e-10, "cubic B-spline t err: {}", (inv1.t - t0).abs());
        assert!((inv1.distance - 0.002).abs() <= 1e-12, "cubic B-spline distance err");
        let foot_d = c.eval(inv1.t, 1).unwrap();
        let diff = [foot_d.p[0] - q[0], foot_d.p[1] - q[1], foot_d.p[2] - q[2]];
        let td = foot_d.d1.unwrap();
        let cos_orth = (diff[0] * td[0] + diff[1] * td[1] + diff[2] * td[2]).abs()
            / ((diff[0] * diff[0] + diff[1] * diff[1] + diff[2] * diff[2]).sqrt()
                * (td[0] * td[0] + td[1] * td[1] + td[2] * td[2]).sqrt());
        assert!(cos_orth < 1e-11, "curve foot not orthogonal to tangent: cos={cos_orth}");
    }

    // 3. Multi-patch bicubic surface inversion: offset along exact unit normal -> recovers exact (u, v)!
    let s = bicubic_saddle_surface();
    for &(u0, v0, off) in &[(0.22, 0.31, 0.004), (0.73, 0.19, -0.005), (0.48, 0.67, 0.003), (0.81, 0.84, -0.002)] {
        let d = s.eval(u0, v0, 1).unwrap();
        let n = s.normal(u0, v0).unwrap().unwrap();
        let q = [d.p[0] + off * n[0], d.p[1] + off * n[1], d.p[2] + off * n[2]];
        let inv1 = invert_surface(&s, q).unwrap();
        let inv2 = invert_surface(&s, q).unwrap();
        assert_eq!(inv1.status, Status::Certified { tie: false });
        assert_eq!(inv1.u.to_bits(), inv2.u.to_bits(), "invert_surface u must be D0 bit-identical");
        assert_eq!(inv1.v.to_bits(), inv2.v.to_bits(), "invert_surface v must be D0 bit-identical");
        assert!((inv1.u - u0).abs() < 1e-10, "surface u err: {}", (inv1.u - u0).abs());
        assert!((inv1.v - v0).abs() < 1e-10, "surface v err: {}", (inv1.v - v0).abs());
        assert!((inv1.distance - off.abs()).abs() <= 1e-12, "surface distance err");
    }
}
