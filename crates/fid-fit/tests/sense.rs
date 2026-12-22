//! REQ-KRN.LSQ.TRAIT-007 with D-098: noise does not turn round the direction of a face or an axis that lies
//! along a coordinate axis, or at 30, 45 or 60 degrees between two of them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_fit::contract::{
    normalize_direction, normalize_direction2, sign_turns, Fit, FitParams, FittedFeature, Method, PointsView, V3,
};
use fid_fit::ls_cyl::CylinderLs;
use fid_fit::ls_lin::PlaneLs;

/// The nominal directions: along the axes, and between every two of them.
fn nominal() -> Vec<V3> {
    let mut out = Vec::new();
    for (i, j) in [(0, 1), (1, 2), (0, 2)] {
        for a in [0.0_f64, 30.0, 45.0, 60.0, 90.0, 120.0, 135.0, 150.0] {
            let mut d = [0.0; 3];
            d[i] = a.to_radians().cos();
            d[j] = a.to_radians().sin();
            out.push(d);
        }
    }
    out
}

fn random(mut s: u64) -> impl FnMut() -> f64 {
    move || {
        s = s.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        2.0 * ((s >> 11) as f64 / 2f64.powi(53)) - 1.0
    }
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[test]
fn noise_does_not_turn_the_common_directions() {
    let mut u = random(1);
    for d in nominal() {
        let kept = normalize_direction(d).unwrap();
        for noise in [1e-16, 1e-9, 1e-3, 2e-2] {
            for _ in 0..200 {
                let e = [d[0] + noise * u(), d[1] + noise * u(), d[2] + noise * u()];
                let n = normalize_direction(e).unwrap();
                assert!(dot(n, kept) > 0.99, "{d:?} {e:?} {n:?}");
                // Both of two opposite directions give the same bits.
                assert_eq!(normalize_direction(e.map(|x| -x)).unwrap(), n);
                assert!(!sign_turns(&n));
            }
        }
    }
    for a in 0..360 {
        let a = f64::from(a).to_radians();
        let d = [a.cos(), a.sin()];
        let n = normalize_direction2(d).unwrap();
        assert_eq!(normalize_direction2(d.map(|x| -x)).unwrap(), n);
        assert!(n[1] >= 0.4375 || (n[1].abs() < 0.4375 && n[0] > 0.0), "{n:?}");
    }
}

/// The same through a fit: a face and a shaft, measured twenty times.
#[test]
fn a_part_measured_again_keeps_its_directions() {
    let mut u = random(2);
    for d in nominal() {
        let e1 = if d[0].abs() < 0.9 { [0.0, -d[2], d[1]] } else { [d[2], 0.0, -d[0]] };
        let l = dot(e1, e1).sqrt();
        let e1 = e1.map(|x| x / l);
        let e2 = [d[1] * e1[2] - d[2] * e1[1], d[2] * e1[0] - d[0] * e1[2], d[0] * e1[1] - d[1] * e1[0]];
        let place = |a: f64, b: f64, h: f64| [0, 1, 2].map(|k| 0.1 + a * e1[k] + b * e2[k] + h * d[k]);
        let (mut face, mut shaft): (Option<V3>, Option<V3>) = (None, None);
        for _ in 0..20 {
            let (mut p, mut q) = (Vec::new(), Vec::new());
            for i in 0..40 {
                let t = 2.399_963 * f64::from(i);
                p.extend(place(0.02 * u(), 0.02 * u(), 5e-6 * u()));
                let r = 0.01 + 5e-6 * u();
                q.extend(place(r * t.cos(), r * t.sin(), 0.001 * f64::from(i)));
            }
            let fit = |f: &dyn Fit, q: &[f64]| {
                f.fit(&PointsView::new(q, None).unwrap(), &FitParams::new(Method::LeastSquares), Some(0))
                    .unwrap()
                    .feature
            };
            let FittedFeature::Plane { n, .. } = fit(&PlaneLs, &p) else { panic!() };
            let FittedFeature::Cylinder { d: axis, .. } = fit(&CylinderLs, &q) else { panic!() };
            assert!(dot(*face.get_or_insert(n), n) > 0.99, "face {d:?} {n:?}");
            assert!(dot(*shaft.get_or_insert(axis), axis) > 0.99, "shaft {d:?} {axis:?}");
        }
    }
}
