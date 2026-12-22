//! `KRN.ENV.MCC.CVX`: the minimum circumscribed circle and sphere against the exact oracle of
//! `fixtures/fit/make_mcc_cvx_fixtures.py` and the Welzl ball of `KRN.ENV.XCHK`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

#[path = "common/synth.rs"]
mod synth;

use fid_fit::contract::{encode, Constraint, Fit, FitError, FitParams, FittedFeature, Method, PointsView, Primitive};
use fid_fit::mcc_cvx::{
    algorithm, algorithm_ids, check_agreement, check_defined, command_rows, fit_mcc_circle2d, fit_mcc_sphere, MccBall,
    MccCircle2Fit, MccSphereFit, GAP_TOL, INSIDE_TOL, MCC_DEFINED,
};
use fid_fit::xchk::{mcc_circle2d_welzl, mcc_sphere_welzl, Enclosing};
use fid_kci::{check, parse_card};
use fid_testkit::Sha256Hasher;
use fid_types::{Determinism, SideEffect};
use std::sync::OnceLock;
use synth::Case;

const CASES: &str = include_str!("../../../fixtures/fit/mcc-cvx-v1/cases.txt");
const CARDS: [&str; 2] =
    [include_str!("../cards/fit.circle2.mc@1.0.0.toml"), include_str!("../cards/fit.sphere.mc@1.0.0.toml")];
/// REQ-003: agreement with the Welzl ball, metres.
const AGREE: f64 = 1e-9;

fn params() -> FitParams {
    FitParams::new(Method::MinimumCircumscribed)
}

fn run(c: &Case) -> Result<MccBall, FitError> {
    let view = PointsView::new(&c.xyz, None).unwrap();
    if c.word("kind") == "circle" {
        fit_mcc_circle2d(&view, &params())
    } else {
        fit_mcc_sphere(&view, &params())
    }
}

fn welzl(c: &Case) -> Enclosing {
    if c.word("kind") == "circle" {
        let xy: Vec<[f64; 2]> = c.xyz.chunks_exact(3).map(|p| [p[0], p[1]]).collect();
        mcc_circle2d_welzl(&xy, 7).unwrap()
    } else {
        let xyz: Vec<[f64; 3]> = c.xyz.chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect();
        mcc_sphere_welzl(&xyz, 7).unwrap()
    }
}

fn results() -> &'static [(Case, MccBall)] {
    static R: OnceLock<Vec<(Case, MccBall)>> = OnceLock::new();
    R.get_or_init(|| {
        synth::load(CASES)
            .into_iter()
            .map(|c| {
                let m = run(&c).unwrap_or_else(|e| panic!("{}: {e}", c.id));
                (c, m)
            })
            .collect()
    })
}

fn centre_radius(f: &FittedFeature) -> (Vec<f64>, f64) {
    match f {
        FittedFeature::Circle2 { c, r } => (c.to_vec(), *r),
        FittedFeature::Sphere { c, r } => (c.to_vec(), *r),
        _ => panic!("{f:?}"),
    }
}

/// AC-1, REQ-001 and REQ-002: the exact optimum, its contacts and the gap.
#[test]
fn the_optimum_of_the_exact_oracle() {
    assert_eq!(results().len(), 12);
    for (c, m) in results() {
        let (centre, r) = centre_radius(&m.feature);
        // The centred points carry the rounding of coordinates up to 2.7 km from the origin.
        let tol = if c.id.ends_with("far") { 1e-12 } else { 2e-15 };
        assert!((r - c.num("radius")).abs() <= tol, "{}: {r}", c.id);
        for (x, y) in centre.iter().zip(c.nums("centre")) {
            assert!((x - y).abs() <= tol, "{}: {x} {y}", c.id);
        }
        assert_eq!(m.contacts, c.ids("contacts"), "{}", c.id);
        assert!(m.duality_gap > 0.0 && m.duality_gap <= GAP_TOL, "{}: {}", c.id, m.duality_gap);
        assert!(m.conic_start, "{}", c.id);
        assert!(m.max_violation <= INSIDE_TOL && m.residuals.len() == c.n());
        assert!(m.multipliers.iter().all(|&l| l > 0.0) && m.multipliers.len() == m.contacts.len());
    }
}

/// AC-1 and AC-2: the Welzl ball agrees on every case, and a shift of 1e-8 m is reported with the
/// case.
#[test]
fn agrees_with_welzl_and_reports_a_shift() {
    for (c, m) in results() {
        let w = welzl(c);
        check_agreement(&c.id, m, &w, AGREE).unwrap();
        let mut shifted = Vec::new();
        for k in 0..2 {
            let mut bad = m.clone();
            match &mut bad.feature {
                FittedFeature::Circle2 { c, r } => *[&mut c[0], r][k] += 1e-8,
                FittedFeature::Sphere { c, r } => *[&mut c[2], r][k] += 1e-8,
                _ => unreachable!(),
            }
            shifted.push(bad);
        }
        for bad in shifted {
            let d = check_agreement(&c.id, &bad, &w, AGREE).unwrap_err();
            assert_eq!(d.case_id, c.id);
            assert!(d.centre > AGREE || d.radius > AGREE);
        }
    }
}

/// AC-3 and REQ-004.
#[test]
fn undefined_for_other_primitives() {
    for &p in Primitive::ALL {
        let want = FitError::MethodUndefined { primitive: p, method: Method::MinimumCircumscribed };
        if MCC_DEFINED.contains(&p) {
            check_defined(p).unwrap();
        } else {
            assert_eq!(check_defined(p), Err(want));
            assert_eq!(algorithm(p), Err(want));
        }
    }
    let e = algorithm(Primitive::Plane).unwrap_err();
    assert_eq!((e.code(), e.to_string().as_str()), ("method_undefined", "fit: method mc undefined for plane"));
    assert_eq!(algorithm(Primitive::Cylinder), Err(FitError::InvalidParams { field: "primitive" }));
}

/// Points at equal distances, where every subset around the centre is optimal: a ring and the
/// corners of a cube.
#[test]
fn many_equal_contacts() {
    let ring: Vec<f64> = (0..720)
        .flat_map(|i| {
            let t = f64::from(i) * std::f64::consts::PI / 360.0;
            [0.3 + 0.01 * fid_num::f::cos(t).unwrap(), -0.2 + 0.01 * fid_num::f::sin(t).unwrap(), 0.0]
        })
        .collect();
    let m = fit_mcc_circle2d(&PointsView::new(&ring, None).unwrap(), &params()).unwrap();
    let (c, r) = centre_radius(&m.feature);
    assert!((r - 0.01).abs() < 1e-16 && (c[0] - 0.3).abs() < 1e-15 && (c[1] + 0.2).abs() < 1e-15, "{c:?} {r}");
    let cube: Vec<f64> = (0..8).flat_map(|i| [0, 1, 2].map(|b| if i >> b & 1 == 1 { 0.01 } else { -0.01 })).collect();
    let m = fit_mcc_sphere(&PointsView::new(&cube, None).unwrap(), &params()).unwrap();
    let (c, r) = centre_radius(&m.feature);
    assert!((r - 0.01 * 3.0_f64.sqrt()).abs() < 1e-16 && c.iter().all(|x| x.abs() < 1e-16), "{c:?} {r}");
}

#[test]
fn a_projection_plane_and_refusals() {
    // A circle of radius 5 mm about the x axis, seen along x: contacts at (y, z) = (5, 0) and (-3, 4)
    // and (0, -5), a point inside.
    let pts = [1.0, 0.005, 0.0, 2.0, -0.003, 0.004, 3.0, 0.0, -0.005, 4.0, 0.001, 0.001];
    let view = PointsView::new(&pts, None).unwrap();
    let mut p = params();
    p.constraints = vec![Constraint::ProjectionPlane { p: [9.0, 0.0, 0.0], n: [1.0, 0.0, 0.0] }];
    let m = fit_mcc_circle2d(&view, &p).unwrap();
    let (c, r) = centre_radius(&m.feature);
    assert!((r - 0.005).abs() < 1e-17 && c.iter().all(|x| x.abs() < 1e-17), "{c:?} {r}");
    assert_eq!(m.contacts, [0, 1, 2]);
    let bad = |field| Err(FitError::InvalidParams { field });
    assert_eq!(fit_mcc_sphere(&view, &p), bad("constraints"));
    p.constraints = vec![Constraint::FixedRadius(1.0)];
    assert_eq!(fit_mcc_circle2d(&view, &p), bad("constraints"));
    assert_eq!(fit_mcc_circle2d(&view, &FitParams::new(Method::MinimumZone)), bad("method"));
    p = params();
    p.weights = fid_fit::contract::Weights::PerPoint(vec![1.0; 4]);
    assert_eq!(fit_mcc_circle2d(&view, &p), bad("weights"));

    let of = |xyz: &[f64], sphere: bool| {
        let v = PointsView::new(xyz, None).unwrap();
        if sphere { fit_mcc_sphere(&v, &params()) } else { fit_mcc_circle2d(&v, &params()) }.unwrap_err()
    };
    assert_eq!(of(&pts[..6], false), FitError::TooFewPoints { n: 2, need: 3 });
    assert_eq!(of(&pts[..9], true), FitError::TooFewPoints { n: 3, need: 4 });
    assert_eq!(of(&[0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 2.0, 2.0, 0.0], false).code(), "collinear");
    assert_eq!(of(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0], true).code(), "coplanar");
}

/// AC-4: the bits of the results of the trait on every target.
#[test]
fn output_bits() {
    let mut h = Sha256Hasher::new();
    for (c, m) in results() {
        let view = PointsView::new(&c.xyz, None).unwrap();
        let r = if c.word("kind") == "circle" {
            MccCircle2Fit.fit(&view, &params(), None)
        } else {
            MccSphereFit.fit(&view, &params(), Some(3))
        }
        .unwrap();
        assert_eq!(r.feature, m.feature);
        let cert = r.certificate.as_ref().unwrap();
        assert_eq!(cert.gap, m.duality_gap);
        assert_eq!(cert.support, m.contacts.iter().map(|&i| i as usize).collect::<Vec<_>>());
        h.update(&encode(&r).unwrap());
    }
    assert_eq!(h.finish(), "sha256:a1b0e7241cd89f0185b171701d9e6a9c7f9d8b5791399bb3aa8067ae66466f72");
}

/// AC-5 and the command rows.
#[test]
fn cards_and_rows() {
    let ids = CARDS.map(|t| parse_card(t).unwrap().id);
    assert_eq!(ids, algorithm_ids());
    assert!(check(&algorithm_ids(), &ids).is_clean());
    let rows = command_rows().unwrap();
    assert_eq!(rows.iter().map(|r| r.command.as_str()).collect::<Vec<_>>(), ["fit.mc_circle2@1", "fit.mc_sphere@1"]);
    for r in &rows {
        r.validate().unwrap();
        assert_eq!((r.side_effect, r.dry_run, r.determinism), (SideEffect::W2, SideEffect::R1, Determinism::D0));
    }
}

/// Rings with one to twelve lobes, down to a form of a few rounding errors, where many circles are
/// nearly the smallest one: always a proven circle, and never larger than the reference circle.
#[test]
fn lobed_rings_have_a_proven_circle() {
    for lobes in 1..=12u32 {
        for n in [8usize, 12, 24, 36, 60, 90] {
            for form in [1e-2, 1e-4, 8e-6, 1e-8, 1e-12, 1e-15] {
                let mut q = Vec::with_capacity(3 * n);
                for i in 0..n {
                    let t = std::f64::consts::TAU * i as f64 / n as f64;
                    let r = 0.01 + 0.01 * form * (f64::from(lobes) * t).cos();
                    q.extend([r * t.cos() + 0.1, r * t.sin() - 0.2, 0.0]);
                }
                let pts = PointsView::new(&q, None).unwrap();
                let m = fit_mcc_circle2d(&pts, &params()).unwrap_or_else(|e| panic!("{lobes} {n} {form}: {e:?}"));
                let (c, r) = centre_radius(&m.feature);
                let reach = q.chunks_exact(3).map(|p| (p[0] - c[0]).hypot(p[1] - c[1])).fold(0.0, f64::max);
                assert!((reach - r).abs() <= INSIDE_TOL, "{lobes} {n} {form}: {reach} {r}");
                assert!(m.duality_gap <= GAP_TOL && r <= 0.01 * (1.0 + form) + GAP_TOL, "{lobes} {n} {form}: {r}");
            }
        }
    }
}

/// `n` even steps around a circle from the angle `phase`.
fn ring(n: u32, phase: f64) -> Vec<f64> {
    let at = |i: u32| std::f64::consts::TAU * f64::from(i) / f64::from(n) + phase;
    (0..n).flat_map(|i| [0.01 * at(i).cos() + 0.003, 0.01 * at(i).sin() - 0.002, 0.0]).collect()
}

/// Points that all lie on the smallest circle or ball, at every phase: many subsets have it, up to
/// rounding, and some of them have their centre outside themselves.
#[test]
fn rings_and_boxes_at_every_phase() {
    for n in 3..=36u32 {
        for k in 0..100u32 {
            let q = ring(n, 0.0777 * f64::from(k));
            let m = fit_mcc_circle2d(&PointsView::new(&q, None).unwrap(), &params());
            let m = m.unwrap_or_else(|e| panic!("{n} {k}: {e}"));
            assert!((centre_radius(&m.feature).1 - 0.01).abs() < 1e-15 && m.duality_gap <= GAP_TOL, "{n} {k}");
        }
    }
    for k in 0..300u32 {
        let (a, b) = (0.0777 * f64::from(k), 0.0313 * f64::from(k));
        let mut q = Vec::new();
        for i in 0..8u32 {
            let s = |j: u32, x: f64| if i >> j & 1 == 1 { x } else { -x };
            let (x, y, z) = (s(0, 0.003), s(1, 0.004), s(2, 0.012));
            let (x, y) = (x * a.cos() - y * a.sin(), x * a.sin() + y * a.cos());
            q.extend([x, y * b.cos() - z * b.sin(), y * b.sin() + z * b.cos()]);
        }
        let m = fit_mcc_sphere(&PointsView::new(&q, None).unwrap(), &params()).unwrap_or_else(|e| panic!("{k}: {e}"));
        assert!((centre_radius(&m.feature).1 - 0.013).abs() < 1e-15, "{k}");
    }
    let q = [0.0, 1.0, 0.0, 0.0, 2.0, 0.0, -3.0, 2.0, 0.0, -1.0, 1.0, 0.0, -1.0, 3.0, 0.0];
    fit_mcc_circle2d(&PointsView::new(&q, None).unwrap(), &params()).unwrap();
}

/// The gap of 1e-12 m that the spec asks for is below the rounding of a part of 100 m.
#[test]
fn a_huge_part_is_refused_by_its_size() {
    let q: Vec<f64> = ring(12, 0.3).iter().map(|x| 1e4 * x).collect();
    let e = fit_mcc_circle2d(&PointsView::new(&q, None).unwrap(), &params()).unwrap_err();
    assert!(e.to_string().contains("rounding_above_limit"), "{e}");
}

/// A place that was probed many times decides nothing more than once, wherever its copies stand.
#[test]
fn repeated_contacts() {
    for (copies, twins) in (1..=9).flat_map(|c| [1, 4, 5, 9].map(|t| (c, t))) {
        for turn in 0..copies + twins + 3 {
            let flat = [[0.0, 0.004, 0.0], [0.002, -0.003, 0.0], [0.0, 0.0, 0.0]];
            let solid = [[0.0, 0.004, 0.0], [0.002, -0.003, 0.001], [0.0, 0.0, 0.002]];
            for (dim, rest) in [(2, flat), (3, solid)] {
                let mut p = vec![[0.01, 0.0, 0.0]; copies];
                p.extend(vec![[-0.01, 0.0, 0.0]; twins]);
                p.extend(rest);
                p.rotate_left(turn);
                let q: Vec<f64> = p.into_iter().flatten().collect();
                let pts = PointsView::new(&q, None).unwrap();
                let m = if dim == 2 { fit_mcc_circle2d(&pts, &params()) } else { fit_mcc_sphere(&pts, &params()) };
                let m = m.unwrap_or_else(|e| panic!("{dim} {copies} {twins} {turn}: {e}"));
                assert!((centre_radius(&m.feature).1 - 0.01).abs() < 1e-15, "{dim} {copies} {twins} {turn}");
            }
        }
    }
}
