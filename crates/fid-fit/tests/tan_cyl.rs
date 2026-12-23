//! `KRN.ENV.TAN.CYL`: lobed bores and shafts whose optimum follows from their symmetry, and an adversary of
//! its own that tries to beat every result on random clouds.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use fid_fit::contract::{encode, Constraint, Fit, FitError, FitParams, FittedFeature, Method, PointsView};
use fid_fit::tan_cyl::{fit_tan_cylinder, Side, TanCylinder, TanCylinderParams, TanCylinderResult};
use fid_fit::tan_plane::Optimality;
use fid_fit::tan_rock::TanVariant;
use std::f64::consts::TAU;

const R: f64 = 0.01;

fn random(mut s: u64) -> impl FnMut() -> f64 {
    move || {
        s = s.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (s >> 11) as f64 / 2f64.powi(53)
    }
}

fn how(variant: TanVariant, side: Side) -> TanCylinderParams {
    TanCylinderParams { variant: Some(variant), side: Some(side), side_tol: 1e-12, rock_tol: 1e-9, starts: 8 }
}

fn params(direction: Option<[f64; 3]>, radius: Option<f64>) -> FitParams {
    let mut p = FitParams::new(Method::Tangential);
    p.constraints.extend(direction.map(Constraint::FixedAxisDirection));
    p.constraints.extend(radius.map(Constraint::FixedRadius));
    p
}

fn run(q: &[f64], p: &FitParams, tp: &TanCylinderParams) -> Result<TanCylinderResult, FitError> {
    fit_tan_cylinder(&PointsView::new(q, None).unwrap(), p, tp, Some(2))
}

/// The axis of the parts: along (0.6, 0, 0.8) through (0.1, -0.05, 0.02).
const E1: [f64; 3] = [0.8, 0.0, -0.6];
const D: [f64; 3] = [0.6, 0.0, 0.8];

fn place(x: f64, y: f64, z: f64) -> [f64; 3] {
    [0.1 + x * E1[0] + z * D[0], -0.05 + y, 0.02 + x * E1[2] + z * D[2]]
}

/// `rows` rings of `n` points with three lobes of the height `f`.
fn lobed(rows: u32, n: u32, f: f64) -> Vec<f64> {
    let mut q = Vec::new();
    for k in 0..rows {
        for i in 0..n {
            let a = TAU * f64::from(i) / f64::from(n);
            let r = R + f * (3.0 * a).cos();
            q.extend(place(r * a.cos(), r * a.sin(), 0.01 * f64::from(k)));
        }
    }
    q
}

/// AC-1 and AC-2 on parts whose optimum is known: the axis of symmetry. The lobes touch a shaft's cylinder,
/// the valleys that of a bore; the depths are `f (1 -+ cos 3a)`, of mean `f` and mean square `1.5 f^2`.
#[test]
fn lobed_parts() {
    for f in [1e-4, 5e-6, 1e-8] {
        for (rows, n) in [(2u32, 24u32), (5, 24), (4, 240)] {
            let q = lobed(rows, n, f);
            let count = f64::from(rows * n);
            for v in TanVariant::ALL {
                for side in Side::ALL {
                    for held in [true, false] {
                        let name = format!("{f:e} {rows}x{n} {v:?} {side:?} {held}");
                        let r = run(&q, &params(held.then_some(D), None), &how(*v, side))
                            .unwrap_or_else(|e| panic!("{name}: {e}"));
                        let FittedFeature::Cylinder { p, d, r: radius } = r.feature else { panic!() };
                        let (want, tol) = match v {
                            TanVariant::ExternalMinimax => (2.0 * f, 1e-15),
                            TanVariant::ConstrainedL1 => (count * f, count * 1e-15),
                            TanVariant::ConstrainedL2 => (count * 1.5 * f * f, count * 4.0 * f * 1e-15),
                        };
                        assert!((r.objective - want).abs() <= tol, "{name}: {:e} against {want:e}", r.objective);
                        let sign = if side == Side::Outer { 1.0 } else { -1.0 };
                        assert!((radius - (R + sign * f)).abs() < 2e-15, "{name}: {radius}");
                        let w = [p[0] - 0.1, p[1] + 0.05, p[2] - 0.02];
                        let z = w[0] * D[0] + w[2] * D[2];
                        let off = [w[0] - z * D[0], w[1], w[2] - z * D[2]];
                        assert!(off.iter().all(|x| x.abs() < 1e-7 * f + 1e-14), "{name}: {off:?}");
                        if held {
                            assert_eq!(d, D, "{name}");
                        }
                        assert_eq!((r.max_violation, r.depths.iter().any(|t| *t < 0.0)), (0.0, false));
                        assert_eq!(r.contacts.len() as u32, 3 * rows, "{name}");
                        let known = held || *v == TanVariant::ExternalMinimax;
                        assert_eq!(r.lower_bound.is_some(), known, "{name}");
                        // The bound of the free minimax is that of the minimum zone, which stops at a hundredth.
                        let open = r.objective - r.lower_bound.unwrap_or(0.0);
                        assert!(!known || open <= if held { 1.1e-6 } else { 0.0101 } * want, "{name}: {open:e}");
                        assert_eq!(r.optimality == Optimality::Global, open <= 2e-4 * want, "{name}: {open:e}");
                        assert!(r.agreement || !known, "{name}");
                    }
                }
            }
        }
    }
}

/// The objective of the axis through two points, by its definition.
fn objective(q: &[f64], a: [f64; 3], b: [f64; 3], v: TanVariant, side: Side, radius: Option<f64>) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    let rho: Vec<f64> = q
        .chunks(3)
        .map(|p| {
            let w = [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
            let c = [w[1] * d[2] - w[2] * d[1], w[2] * d[0] - w[0] * d[2], w[0] * d[1] - w[1] * d[0]];
            (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt() / l
        })
        .collect();
    let (hi, lo) = rho.iter().fold((0.0, f64::INFINITY), |(h, l), r| (f64::max(h, *r), f64::min(l, *r)));
    let r = radius.unwrap_or(if side == Side::Inner { lo } else { hi });
    let s = if side == Side::Inner { 1.0 } else { -1.0 };
    let t = rho.iter().map(|x| s * (x - r));
    if t.clone().any(|t| t < -1e-12) {
        return f64::INFINITY;
    }
    match v {
        TanVariant::ExternalMinimax => t.fold(0.0, f64::max),
        TanVariant::ConstrainedL1 => t.sum(),
        TanVariant::ConstrainedL2 => t.map(|t| t * t).sum(),
    }
}

/// No random step of any size from a result is better, and with a fixed direction nothing on a grid over
/// half the radius either. What is called proven is not beaten from anywhere.
#[test]
fn nothing_beats_a_result() {
    let mut u = random(3);
    let (mut proven, mut open) = (0, 0);
    for k in 0..160 {
        let (n, form) = (8 + k % 23, [1e-3, 1e-4, 1e-5][k % 3]);
        let arc = if k % 5 == 0 { 4.0 } else { TAU };
        let mut q = Vec::new();
        for _ in 0..n {
            let (a, r) = (arc * u(), R + form * (u() - 0.5));
            q.extend(place(r * a.cos(), r * a.sin(), 0.03 * u()));
        }
        let v = TanVariant::ALL[k / 3 % 3];
        let side = Side::ALL[k % 2];
        let held = k % 4 < 2;
        let p = params(held.then_some(D), None);
        let name = format!("{k} {n} {form:e} {v:?} {side:?} {held}");
        let r = match run(&q, &p, &how(v, side)) {
            Ok(r) => r,
            Err(FitError::UnboundedEnvelope { .. }) => continue,
            // Without one of so few points, the diameter is another one by more than their form.
            Err(FitError::AxisAmbiguous { .. }) if n < 10 && !held => continue,
            Err(e) => panic!("{name}: {e}"),
        };
        let global = r.optimality == Optimality::Global;
        proven += u32::from(global);
        open += u32::from(!global);
        assert_eq!(
            global,
            held || v == TanVariant::ExternalMinimax
                && r.lower_bound.is_some_and(|low| r.objective - low <= fid_fit::tan_cyl::PROVEN * r.objective)
        );
        let FittedFeature::Cylinder { p: at, d, .. } = r.feature else { panic!() };
        let ends = [-0.02, 0.02].map(|z| [0, 1, 2].map(|j| at[j] + z * d[j]));
        let own = objective(&q, ends[0], ends[1], v, side, None);
        assert!((own - r.objective).abs() <= 1e-9 * own, "{name}: {own:e} {:e}", r.objective);
        let slack = 1e-6 * own;
        for _ in 0..4000 {
            let size = form * 10f64.powf(1.0 - 6.0 * u());
            let mut to = ends;
            let step = [0; 3].map(|_| size * (u() - 0.5));
            for (e, end) in to.iter_mut().enumerate() {
                for j in 0..3 {
                    end[j] += if held || e == 0 { step[j] } else { size * (u() - 0.5) };
                }
            }
            let other = objective(&q, to[0], to[1], v, side, None);
            assert!(other >= own - slack, "{name}: {other:e} beats {own:e}");
        }
        if held {
            for i in -40..=40 {
                for j in -40..=40 {
                    let (x, y) = (R * f64::from(i) / 80.0, R * f64::from(j) / 80.0);
                    let to = [place(x, y, 0.0), place(x, y, 0.03)];
                    let other = objective(&q, to[0], to[1], v, side, None);
                    assert!(other >= r.lower_bound.unwrap() * (1.0 - 1e-9), "{name}: {x} {y}: {other:e}");
                }
            }
        }
    }
    println!("{proven} proven, {open} not");
    assert!(proven > 60 && open > 30, "{proven} {open}");
}

/// REQ-004 and AC-3: a simulator that is too large for the bore, or too small for the shaft; and one that
/// fits, which leans on the part.
#[test]
fn a_given_radius() {
    let q = lobed(4, 24, 5e-5);
    for v in TanVariant::ALL {
        for held in [true, false] {
            for (side, r, fits) in [
                (Side::Inner, R - 5e-5 + 1e-4, false),
                (Side::Inner, R - 5e-5 - 1e-5, true),
                (Side::Outer, R + 5e-5 - 1e-4, false),
                (Side::Outer, R + 5e-5 + 1e-5, true),
            ] {
                let name = format!("{v:?} {side:?} {r} {held}");
                let got = run(&q, &params(held.then_some(D), Some(r)), &how(*v, side));
                if !fits {
                    let e = got.unwrap_err();
                    assert_eq!(e, FitError::Undefined { reason: "no_feasible_tangent" }, "{name}");
                    assert_eq!(e.code(), "undefined");
                    continue;
                }
                // A cylinder with room can rest nowhere: then there is no tangent.
                let got = match got {
                    Err(FitError::Undefined { reason: "no_contact" }) => continue,
                    r => r.unwrap_or_else(|e| panic!("{name}: {e}")),
                };
                let FittedFeature::Cylinder { r: radius, .. } = got.feature else { panic!() };
                assert!((radius - r).abs() < 1e-17, "{name}");
                assert!(got.max_violation <= 1e-12 && !got.contacts.is_empty(), "{name}: {:e}", got.max_violation);
                assert_eq!(got.optimality == Optimality::Global, held, "{name}");
            }
        }
    }
}

#[test]
fn refusals_and_the_trait() {
    let q = lobed(4, 24, 1e-5);
    let pts = PointsView::new(&q, None).unwrap();
    let good = how(TanVariant::ConstrainedL1, Side::Outer);
    let field = |p: &FitParams, tp: &TanCylinderParams| match run(&q, p, tp) {
        Err(FitError::InvalidParams { field }) => field,
        other => panic!("{other:?}"),
    };
    let p = params(None, None);
    assert_eq!(field(&p, &TanCylinderParams { variant: None, ..good }), "variant");
    assert_eq!(field(&p, &TanCylinderParams { side: None, ..good }), "side");
    assert_eq!(field(&p, &TanCylinderParams { side_tol: -1.0, ..good }), "side_tol");
    assert_eq!(field(&p, &TanCylinderParams { rock_tol: f64::NAN, ..good }), "rock_tol");
    assert_eq!(field(&p, &TanCylinderParams { starts: 0, ..good }), "starts");
    assert_eq!(field(&FitParams::new(Method::LeastSquares), &good), "method");
    assert!(TanCylinder::new(TanCylinderParams { side: None, ..good }).is_err());

    // Without a proof the trait refuses, and says so to who asks for the flag.
    let fit = TanCylinder::new(good).unwrap();
    assert!(matches!(fit.fit(&pts, &p, None), Err(FitError::FlaggedFit { local_optimum_only: true, .. })));
    let (r, flag) = fit.fit_flagged(&pts, &p, None).unwrap();
    assert!(flag && r.certificate.unwrap().gap > 5e-6);
    let r = fit.fit(&pts, &params(Some(D), None), None).unwrap();
    assert!(r.certificate.unwrap().gap <= 1.1e-11 && r.stats.max == 0.0);

    // The rest is as good as the fit says also for a part of a bore.
    let part: Vec<f64> = q.chunks(3).enumerate().filter(|(i, _)| i % 24 < 5).flat_map(|(_, p)| p.to_vec()).collect();
    let e = run(&part, &params(Some(D), None), &how(TanVariant::ConstrainedL1, Side::Inner));
    assert!(e.unwrap().optimality == Optimality::Global);
}

/// AC-4: the same bits on every machine.
#[test]
fn output_bits() {
    let mut bytes = Vec::new();
    let mut u = random(9);
    let mut q = lobed(4, 24, 2e-5);
    q.iter_mut().for_each(|x| *x += 1e-6 * u());
    for v in TanVariant::ALL {
        for side in Side::ALL {
            for held in [true, false] {
                let fit = TanCylinder::new(how(*v, side)).unwrap();
                let pts = PointsView::new(&q, None).unwrap();
                let (r, _) = fit.fit_flagged(&pts, &params(held.then_some(D), None), Some(2)).unwrap();
                bytes.extend(encode(&r).unwrap());
            }
        }
    }
    let mut h = fid_testkit::Sha256Hasher::new();
    h.update(&bytes);
    let got = h.finish();
    assert_eq!(got, "sha256:0e459e7f37b932ed20a446d9c210e4129e1dcb5ba2c5f158490712ec2c7e61b8");
}

/// The review of 95d662f6: a point that `side_tol` lets stand on the wrong side takes nothing off the sum
/// of the others, and a result that needs the tolerance is not proven.
#[test]
fn the_tolerance_buys_nothing() {
    let q = lobed(4, 24, 1e-5);
    for held in [true, false] {
        for side in Side::ALL {
            let mut tp = how(TanVariant::ConstrainedL1, side);
            tp.side_tol = 2e-5;
            let r = run(&q, &params(held.then_some(D), Some(R)), &tp).unwrap();
            let sum: f64 = r.depths.iter().filter(|t| **t > 0.0).sum();
            assert!((r.objective - sum).abs() < 1e-15 && r.objective > 1e-4, "{held} {side:?} {:e}", r.objective);
            assert!(r.max_violation > 1e-6 && r.local_optimum_only, "{held} {side:?} {:e}", r.max_violation);
            assert_eq!(r.optimality, Optimality::StrictLocal);
        }
    }
}

/// A gauge of the very size of a cylinder without form: every point touches.
#[test]
fn a_cylinder_and_its_own_radius() {
    let mut u = random(9);
    for noise in [0.0, 1e-14, 1e-13] {
        for (k, v) in (0..36).zip(TanVariant::ALL.iter().cycle()) {
            let mut q = Vec::new();
            for _ in 0..40 {
                let (a, r) = (TAU * u(), R + noise * (u() - 0.5));
                q.extend(place(r * a.cos(), r * a.sin(), 0.03 * u()));
            }
            let (held, side) = (k % 2 == 0, Side::ALL[k / 2 % 2]);
            let r = run(&q, &params(held.then_some(D), Some(R)), &how(*v, side));
            let r = r.unwrap_or_else(|e| panic!("{noise:e} {k} {v:?} {side:?} {held}: {e}"));
            assert!(r.objective >= 0.0 && r.max_violation <= 1e-12);
        }
    }
}

/// The ring with clearance that was refused as a side violation, and random parts with a gauge that has room
/// somewhere: the centre of the largest empty or the smallest enclosing circle says so.
#[test]
fn a_gauge_that_fits_is_found() {
    let q = [
        [0.999870936053845, 0.0, 0.0],
        [0.9997706919184911, 0.0, 2.0],
        [-0.5002479016860881, 0.8664547821000257, 0.0],
        [-0.49984307692540003, 0.865753605046352, 2.0],
        [-0.49982086145305066, -0.8657151267195273, 0.0],
        [-0.49998113368069613, -0.8659927263608515, 2.0],
    ];
    let z = Some([0.0, 0.0, 1.0]);
    let tp = how(TanVariant::ConstrainedL1, Side::Outer);
    let r = run(&q.concat(), &params(z, Some(1.0101108039571378)), &tp).unwrap();
    assert!(r.max_violation <= 1e-12 && r.optimality == Optimality::Global, "{r:?}");

    let mut u = random(21);
    let (mut fits, mut none) = (0, 0);
    for k in 0..150 {
        let (n, form) = (6 + k % 13, [1e-3, 1e-4, 2e-3][k % 3]);
        let arc = [TAU, 4.0, 2.0][k / 3 % 3];
        let (mut q, mut flat) = (Vec::new(), Vec::new());
        for _ in 0..n {
            let (a, r) = (arc * u(), R + form * (u() - 0.5));
            flat.push([r * a.cos(), r * a.sin()]);
            q.extend(place(r * a.cos(), r * a.sin(), 0.03 * u()));
        }
        let side = Side::ALL[k % 2];
        let v = TanVariant::ALL[k / 2 % 3];
        // A gauge that fits about a random place a little off the middle, by 1 um.
        let c = [form * (u() - 0.5), form * (u() - 0.5)];
        let rho = flat.iter().map(|p| (p[0] - c[0]).hypot(p[1] - c[1]));
        let gauge =
            if side == Side::Inner { rho.fold(f64::INFINITY, f64::min) - 1e-6 } else { rho.fold(0.0, f64::max) + 1e-6 };
        match run(&q, &params(Some(D), Some(gauge)), &how(v, side)) {
            Ok(r) => {
                fits += 1;
                assert!(r.max_violation <= 1e-12);
            }
            // The optimum may lie at the edge of the region, or in the open.
            Err(FitError::UnboundedEnvelope { .. } | FitError::Undefined { reason: "no_contact" }) => none += 1,
            // The start is the least-squares cylinder, which can be far from this place on short arcs.
            Err(FitError::Undefined { reason: "no_feasible_tangent" }) if arc < TAU => none += 1,
            Err(e) => panic!("{k} {n} {form:e} {arc} {side:?} {v:?}: {e}"),
        }
    }
    assert!(fits > 70, "{fits} {none}");
}

/// Form of 10 nm and the usual tolerance of a picometre: the tolerance does not stand in the way of a proof.
#[test]
fn precise_parts_with_a_gauge_are_proven() {
    let mut u = random(5);
    for form in [1e-8, 1e-7] {
        for k in 0..24 {
            let mut q = Vec::new();
            for i in 0..36 {
                let (a, r) = (TAU * f64::from(i) / 36.0, R + form * (u() - 0.5));
                q.extend(place(r * a.cos(), r * a.sin(), 0.03 * u()));
            }
            let (side, v) = (Side::ALL[k % 2], TanVariant::ALL[k / 2 % 3]);
            let gauge = if side == Side::Inner { R - 0.6 * form } else { R + 0.6 * form };
            match run(&q, &params(Some(D), Some(gauge)), &how(v, side)) {
                Ok(r) => assert!(r.optimality == Optimality::Global, "{form:e} {k} {v:?} {side:?} {:?}", r.lower_bound),
                Err(FitError::Undefined { reason: "no_contact" }) => {}
                Err(e) => panic!("{form:e} {k} {v:?} {side:?}: {e}"),
            }
        }
    }
}

/// With clearance the sum about a shaft has many near-optima around the ring.
#[test]
fn clearance_is_proven() {
    for (clearance, r) in [(0.01, 1.0), (0.03, 1.0), (0.03, 10.0)] {
        let q: Vec<f64> = lobed(4, 72, 1e-5).chunks(3).flat_map(|p| [p[0] * r, p[1] * r, p[2] * r]).collect();
        let t0 = std::time::Instant::now();
        let gauge = R * r * (1.0 + clearance);
        let m = run(&q, &params(Some(D), Some(gauge)), &how(TanVariant::ConstrainedL1, Side::Outer)).unwrap();
        eprintln!("{clearance} {r}: {:?} {:?} {:e}", t0.elapsed(), m.optimality, m.objective);
        assert_eq!(m.optimality, Optimality::Global, "{clearance} {r}");
    }
}

/// Starts that give no cylinder do not agree with one: on few points with a given radius that hardly fits, some
/// starts fail while the others meet.
#[test]
fn failed_starts_do_not_agree() {
    let mut u = random(11);
    let (mut all, mut some) = (0, 0);
    for k in 0..60 {
        let q: Vec<f64> = (0..10)
            .flat_map(|_| {
                let (a, z) = (TAU * u(), 0.03 * u());
                let r = R + 2e-5 * (u() - 0.5);
                place(r * a.cos(), r * a.sin(), z)
            })
            .collect();
        let few = TanCylinderParams { starts: 10, ..how(TanVariant::ExternalMinimax, Side::Inner) };
        let Ok(r) = run(&q, &params(None, Some(R + 1e-6 * f64::from(k % 30))), &few) else { continue };
        assert!(r.ended <= r.starts);
        if r.ended < r.starts {
            some += 1;
            assert!(!r.agreement, "{k}: {} of {} starts ended", r.ended, r.starts);
        } else {
            all += 1;
        }
    }
    assert!(all > 0 && some > 5, "{all} {some}");
}
