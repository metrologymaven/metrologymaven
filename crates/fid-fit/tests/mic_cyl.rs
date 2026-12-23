//! `KRN.ENV.MIC.CYL`: the maximum inscribed cylinder against the planted bores of
//! `fixtures/fit/make_mic_cyl_fixtures.py`.
//!
//! On wasm32 run this file with wasmtime and not with Node.js. Node 22.24 (V8) crashes with SIGSEGV after
//! `a_fixed_direction_is_the_circle`, in about half of the runs and in all of them with `--single-threaded`: the
//! garbage collector of V8 fails while it walks an optimised frame (`CommonFrame::IterateTurbofanOptimizedFrame`), at
//! about 110 MB. wasmtime 52 ran the same binary five times of five.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

#[path = "common/synth.rs"]
mod synth;

use fid_fit::contract::{encode, Constraint, Fit, FitError, FitParams, FittedFeature, Method, PointsView, V3};
use fid_fit::mic_cirsph::fit_mic_circle2d;
use fid_fit::mic_cyl::{
    algorithm, fit_mic_cylinder, mic_command_row, CrossOutcome, MicCylinder, MicCylinderFit, MicParams, Optimality,
    INSIDE_TOL,
};
use fid_kci::{check, parse_card};
use fid_testkit::Sha256Hasher;
use fid_types::{Determinism, SideEffect};
use std::sync::OnceLock;
use synth::Case;

const CASES: &str = include_str!("../../../fixtures/fit/mic-cyl-v1/cases.txt");
/// AC-1: `--tr-fraction 0.2 --seed 5`.
const SEED: u64 = 5;

fn mic() -> MicParams {
    MicParams::new(0.2, 1e-9)
}

fn params() -> FitParams {
    FitParams::new(Method::MaximumInscribed)
}

fn run(xyz: &[f64], p: &FitParams) -> Result<MicCylinder, FitError> {
    fit_mic_cylinder(&PointsView::new(xyz, None).unwrap(), p, &mic(), Some(SEED))
}

type Outcome = (Case, Result<MicCylinder, FitError>);

fn results() -> &'static [Outcome] {
    static R: OnceLock<Vec<Outcome>> = OnceLock::new();
    R.get_or_init(|| {
        synth::load(CASES)
            .into_iter()
            .map(|c| {
                let r = run(&c.xyz, &params());
                (c, r)
            })
            .collect()
    })
}

fn cylinder(f: &FittedFeature) -> (V3, V3, f64) {
    let FittedFeature::Cylinder { p, d, r } = *f else { panic!("{f:?}") };
    (p, d, r)
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn norm(a: V3) -> f64 {
    a.iter().map(|x| x * x).sum::<f64>().sqrt()
}

/// AC-1, REQ-001 and REQ-002.
#[test]
fn the_planted_bore() {
    let mut seen = 0;
    for (c, r) in results().iter().filter(|(c, _)| c.has("radius")) {
        seen += 1;
        let m = r.as_ref().unwrap_or_else(|e| panic!("{}: {e}", c.id));
        let (p, d, rad) = cylinder(&m.feature);
        // Coordinates of 700 m carry 1e-13 m of rounding, which the contacts multiply.
        let tol = if c.id == "far" { 5e-12 } else { 5e-15 };
        assert!((rad - c.num("radius")).abs() <= tol, "{}: {rad} {}", c.id, c.num("radius"));
        let (o, a) = (c.nums("centre"), c.nums("axis"));
        let a = [a[0], a[1], a[2]];
        let off = norm(cross([p[0] - o[0], p[1] - o[1], p[2] - o[2]], a));
        assert!(off < 1e-10 && norm(cross(d, a)) < 1e-9, "{}: {off} {}", c.id, norm(cross(d, a)));
        assert_eq!(m.contacts, c.ids("contacts"), "{}", c.id);
        assert!(m.max_violation <= INSIDE_TOL && m.residuals.iter().all(|&x| x >= -INSIDE_TOL));
        assert_eq!(m.residuals.len(), c.n());
        assert_eq!((m.cross_check.outcome, m.optimality), (CrossOutcome::Passed, Optimality::Global), "{}", c.id);
        assert!(!m.local_optimum_only && m.agreement && m.failed_starts == 0, "{}", c.id);
        assert!(m.boundary_distance_m > 0.0 && m.trust_region.fraction() == 0.2);
    }
    assert_eq!(seen, 7);
}

/// AC-2 and REQ-003: a bore scanned over 90 degrees.
#[test]
fn a_quarter_of_a_bore_is_unbounded() {
    let mut seen = 0;
    for (c, r) in results().iter().filter(|(c, _)| c.has("refused")) {
        seen += 1;
        let e = *r.as_ref().unwrap_err();
        assert_eq!(e.code(), c.word("refused"), "{}: {e}", c.id);
        let FitError::UnboundedEnvelope { boundary_distance_m } = e else { panic!("{e}") };
        assert!(boundary_distance_m <= 1e-9, "{}: {boundary_distance_m}", c.id);
        let t = MicCylinderFit { mic: mic() }.fit(&PointsView::new(&c.xyz, None).unwrap(), &params(), Some(SEED));
        assert_eq!(t.unwrap_err().code(), "unbounded_envelope");
    }
    assert_eq!(seen, 2);
    // An exact quarter in even rings.
    let quarter: Vec<f64> =
        rings(|_, _| 0.01).chunks_exact(3).filter(|p| p[0] > 0.0 && p[1] > 0.0).flatten().copied().collect();
    assert_eq!(run(&quarter, &params()).unwrap_err().code(), "unbounded_envelope");
}

/// AC-3 and REQ-004: along a given direction the cylinder is the circle of the projected points.
#[test]
fn a_fixed_direction_is_the_circle() {
    for (c, free) in results().iter().filter(|(c, _)| c.has("radius") && c.n() <= 5000) {
        let a = c.nums("axis");
        let dir = [a[0], a[1], a[2]];
        let mut p = params();
        p.constraints = vec![Constraint::FixedAxisDirection(dir)];
        let m = run(&c.xyz, &p).unwrap_or_else(|e| panic!("{}: {e}", c.id));
        let (at, d, r) = cylinder(&m.feature);
        assert!(norm(cross(d, dir)) < 1e-15);

        let mut q = params();
        q.constraints = vec![Constraint::ProjectionPlane { p: [0.0; 3], n: dir }];
        let circle = fit_mic_circle2d(&PointsView::new(&c.xyz, None).unwrap(), &q, &mic(), Some(SEED)).unwrap();
        let FittedFeature::Circle2 { c: uv, r: rc } = circle.feature else { panic!() };
        assert!((r - rc).abs() <= 1e-12, "{}: {r} {rc}", c.id);
        let (o, e1, e2) = fid_fit::ls_lin::projection_frame(&q).unwrap();
        let w = [0, 1, 2].map(|k| at[k] - (o[k] + uv[0] * e1[k] + uv[1] * e2[k]));
        assert!(norm(cross(w, dir)) <= 1e-12, "{}", c.id);
        assert_eq!(m.contacts, circle.contacts);
        // The free axis is at least as good, and the same direction gives the planted radius or more
        // than it at most by rounding.
        let (_, _, best) = cylinder(&free.as_ref().unwrap().feature);
        assert!(r <= best + 1e-12, "{}: {r} {best}", c.id);
        // The residuals are the distances from the cylinder's surface.
        for (x, res) in c.xyz.chunks_exact(3).zip(&m.residuals).step_by(37) {
            let rho = norm(cross([x[0] - at[0], x[1] - at[1], x[2] - at[2]], d));
            assert!((rho - r - res).abs() < 2e-12, "{}", c.id);
        }
    }
}

fn rings(form: impl Fn(f64, f64) -> f64) -> Vec<f64> {
    let mut xyz = Vec::new();
    for ring in 0..6 {
        for k in 0..24 {
            let t = f64::from(k) * std::f64::consts::PI / 12.0;
            let (s, c) = (fid_num::f::sin(t).unwrap(), fid_num::f::cos(t).unwrap());
            let r = form(t, f64::from(ring));
            xyz.extend([r * c, r * s, 0.004 * f64::from(ring)]);
        }
    }
    xyz
}

/// Rings of evenly spaced points, whose optimum is not a vertex of five contacts: an exact bore, one
/// with three lobes, one with a waist, one with two lobes that turn along it.
#[test]
fn even_rings() {
    let lobes = |n: f64, t: f64| fid_num::f::cos(n * t).unwrap();
    let cases: [(&str, Vec<f64>, f64); 4] = [
        ("exact", rings(|_, _| 0.01), 0.01),
        ("three lobes", rings(|t, _| 0.01 + 8e-6 * lobes(3.0, t)), 0.01 - 8e-6),
        ("waist", rings(|t, z| 0.01 + 8e-6 * lobes(3.0, t) + 1e-6 * (z - 2.0) * (z - 2.0)), 0.01 - 8e-6),
        ("two lobes", rings(|t, z| 0.01 + 8e-6 * lobes(2.0, t + z * std::f64::consts::PI / 12.0)), 0.01 - 8e-6),
    ];
    for (name, xyz, want) in cases {
        let view = PointsView::new(&xyz, None).unwrap();
        for seed in [5, 99] {
            let m = fit_mic_cylinder(&view, &params(), &mic(), Some(seed)).unwrap_or_else(|e| panic!("{name}: {e}"));
            let (_, _, r) = cylinder(&m.feature);
            assert!(r >= want - 1e-15, "{name}: {r}");
            assert!(!m.local_optimum_only && m.optimality == Optimality::Global, "{name}");
            assert!(m.max_violation <= INSIDE_TOL && m.contacts.len() >= 3);
        }
    }
}

#[test]
fn refusals() {
    let c = &results()[0].0;
    let view = PointsView::new(&c.xyz, None).unwrap();
    let bad = |field| Some(FitError::InvalidParams { field });
    for (tr, tol, field) in [(0.0, 1e-9, "tr_fraction"), (0.2, 0.0, "boundary_tol"), (0.2, f64::NAN, "boundary_tol")] {
        assert_eq!(fit_mic_cylinder(&view, &params(), &MicParams::new(tr, tol), None).err(), bad(field));
    }
    let mut p = params();
    p.constraints = vec![Constraint::FixedRadius(0.01)];
    assert_eq!(run(&c.xyz, &p).err(), bad("constraints"));
    assert_eq!(run(&c.xyz, &FitParams::new(Method::MinimumZone)).err(), bad("method"));
    p = params();
    p.weights = fid_fit::contract::Weights::PerPoint(vec![1.0; c.n()]);
    assert_eq!(run(&c.xyz, &p).err(), bad("weights"));
    assert_eq!(run(&c.xyz[..12], &params()).err(), Some(FitError::TooFewPoints { n: 4, need: 5 }));
    // A bore of half length R / 50.
    let flat: Vec<f64> = c.xyz.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2] * 0.01]).collect();
    let e = run(&flat, &params()).unwrap_err();
    assert_eq!(e.code(), "ill_conditioned", "{e}");
}

/// AC-4: the bits of the trait's results on every target.
#[test]
fn output_bits() {
    let mut h = Sha256Hasher::new();
    for (c, r) in results().iter().filter(|(c, _)| c.has("radius") && c.n() <= 5000) {
        let m = r.as_ref().unwrap();
        let view = PointsView::new(&c.xyz, None).unwrap();
        let got = MicCylinderFit { mic: mic() }.fit(&view, &params(), Some(SEED)).unwrap();
        assert_eq!(got.certificate.as_ref().unwrap().support.len(), 5);
        h.update(&encode(&got).unwrap());
        h.update(m.certificate.as_ref().unwrap().digest().as_str().as_bytes());
        h.update(&m.cross_check.cells.to_le_bytes());
    }
    assert_eq!(h.finish(), "sha256:e6d1631b4ec1976614e3eea47a63d8b9b44a942cefa91c15b167009ec71eef86");
}

#[test]
fn card_and_row() {
    let id = parse_card(include_str!("../cards/fit.cylinder.mi@1.0.0.toml")).unwrap().id;
    assert_eq!(id, algorithm());
    assert!(check(&[algorithm()], &[id]).is_clean());
    let r = mic_command_row().unwrap();
    r.validate().unwrap();
    assert_eq!(r.command.as_str(), "fit.mi_cylinder@1");
    assert_eq!((r.side_effect, r.dry_run, r.determinism), (SideEffect::W2, SideEffect::R1, Determinism::D0));
}

/// An ordinary small hole that was refused for one seed in seven, because a 2 x 2 matrix on the way did not converge
/// (`KRN.NUM.LA.SVD`, step 2). Every seed and order gives the same cylinder.
#[test]
fn a_small_hole_with_repeated_points() {
    let text = include_str!("../../../fixtures/fit/small-hole-v1.txt");
    let rows = text.lines().filter(|l| !l.starts_with('#'));
    let points: Vec<[f64; 3]> =
        rows.map(|l| l.split(' ').map(|x| x.parse().unwrap()).collect::<Vec<f64>>().try_into().unwrap()).collect();
    assert_eq!(points.len(), 44);
    let mic = MicParams::new(0.2, 1e-9);
    for k in 0..40 {
        // Another order for each second seed.
        let mut q = points.clone();
        q.rotate_left(if k % 2 == 1 { k } else { 0 });
        let xyz = q.concat();
        let view = PointsView::new(&xyz, None).unwrap();
        let m = fit_mic_cylinder(&view, &FitParams::new(Method::MaximumInscribed), &mic, Some(k as u64 / 2)).unwrap();
        let FittedFeature::Cylinder { r, .. } = m.feature else { panic!() };
        assert!((r - 0.000_554_872_363_587_485).abs() < 1e-15 && !m.local_optimum_only, "{k}: {r}");
    }
}
