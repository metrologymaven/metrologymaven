//! `KRN.MZ.RND.SPH`: the minimum-zone sphere against the oracle of
//! `fixtures/fit/make_mz_sph_fixtures.py`. AC-1 needs the TraCIM sets, which are not here.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

#[path = "common/synth.rs"]
mod synth;

use fid_fit::contract::{encode, Constraint, Fit, FitError, FitParams, FittedFeature, Method, PointsView, StopReason};
use fid_fit::mz_sph::{algorithm, command_row, fit_mz_sphere, MzSphere, MzSphereParams, SphereMz, SIDE_TOL};
use fid_kci::{check, parse_card};
use fid_testkit::Sha256Hasher;
use fid_types::{Determinism, SideEffect};
use std::f64::consts::PI;
use std::sync::OnceLock;
use synth::Case;

const CASES: &str = include_str!("../../../fixtures/fit/mz-sph-v1/cases.txt");
const SEED: u64 = 11;

fn params() -> FitParams {
    let mut p = FitParams::new(Method::MinimumZone);
    p.thresholds.min_coverage = PI / 3.0;
    p
}

fn run(xyz: &[f64], p: &FitParams) -> Result<MzSphere, FitError> {
    fit_mz_sphere(&PointsView::new(xyz, None).unwrap(), p, &MzSphereParams::default(), Some(SEED))
}

type Outcome = (Case, Result<MzSphere, FitError>);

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

/// AC-2, REQ-001 and REQ-003.
#[test]
fn the_planted_zone() {
    let mut seen = 0;
    for (c, r) in results().iter().filter(|(c, _)| c.has("width")) {
        seen += 1;
        let m = r.as_ref().unwrap_or_else(|e| panic!("{}: {e}", c.id));
        // The centred points carry the rounding of coordinates 1 km from the origin.
        let tol = if c.id.ends_with("far") { 1e-12 } else { 1e-14 };
        for (what, got, want) in
            [("width", m.width, "width"), ("outer", m.r_outer, "outer"), ("inner", m.r_inner, "inner")]
        {
            assert!((got - c.num(want)).abs() <= tol, "{} {what}: {got} {}", c.id, c.num(want));
        }
        let FittedFeature::Sphere { c: centre, r: mean } = &m.feature else { panic!() };
        for (x, y) in centre.iter().zip(c.nums("centre")) {
            assert!((x - y).abs() <= tol, "{}: {x} {y}", c.id);
        }
        assert!((mean - 0.5 * (m.r_outer + m.r_inner)).abs() < 1e-16);
        for (side, key) in [(0, "critical_outer"), (1, "critical_inner")] {
            let got: Vec<u32> = m.critical_points.iter().filter(|l| l.side == side).map(|l| l.point).collect();
            assert_eq!(got, c.ids(key), "{}", c.id);
        }
        assert!(!m.local_optimum_only && m.failed_starts == 0, "{}", c.id);
        let half = 0.5 * m.width + SIDE_TOL;
        assert!(m.residuals.len() == c.n() && m.residuals.iter().all(|x| x.abs() <= half));
    }
    assert_eq!(seen, 8);
}

/// AC-3 and REQ-002: a 20-degree cap against a threshold of 60 degrees.
#[test]
fn a_small_cap_is_refused() {
    let (c, r) = results().iter().find(|(c, _)| c.has("refused")).unwrap();
    let e = r.as_ref().unwrap_err();
    assert_eq!(e.code(), c.word("refused"));
    let FitError::InsufficientCoverage { n, coverage, need } = *e else { panic!("{e}") };
    assert_eq!((n, need), (400, PI / 3.0));
    assert!((coverage - PI / 9.0).abs() < 0.02, "{coverage}");
    // The same points pass a threshold of 15 degrees.
    let mut p = params();
    p.thresholds.min_coverage = PI / 12.0;
    assert_ne!(run(&c.xyz, &p).map_err(|e| e.code()).err(), Some("insufficient_coverage"));
}

/// Points on one sphere have a zone of rounding alone, and no certificate.
#[test]
fn an_exact_sphere() {
    let u = [1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, -1.0];
    let xyz: Vec<f64> = u.iter().map(|x| 0.3 + 0.01 * x).collect();
    let m = run(&xyz, &params()).unwrap();
    assert!(m.width < 1e-15 && m.certificate.is_none() && m.critical_points.is_empty(), "{}", m.width);
    let r = SphereMz.fit(&PointsView::new(&xyz, None).unwrap(), &params(), None).unwrap();
    assert_eq!((r.diagnostics.stop, r.certificate), (StopReason::ClosedForm, None));
}

#[test]
fn refusals() {
    let c = &results()[0].0;
    let bad = |field| Some(FitError::InvalidParams { field });
    let mut p = params();
    p.constraints.push(Constraint::FixedRadius(0.01));
    assert_eq!(run(&c.xyz, &p).err(), bad("constraints"));
    assert_eq!(run(&c.xyz, &FitParams::new(Method::LeastSquares)).err(), bad("method"));
    let mut p = params();
    p.weights = fid_fit::contract::Weights::PerPoint(vec![1.0; c.n()]);
    assert_eq!(run(&c.xyz, &p).err(), bad("weights"));
    let view = PointsView::new(&c.xyz, None).unwrap();
    let none = MzSphereParams { starts: 0, ..MzSphereParams::default() };
    assert_eq!(fit_mz_sphere(&view, &params(), &none, None).err(), bad("starts"));
    assert_eq!(run(&c.xyz[..9], &params()).err(), Some(FitError::TooFewPoints { n: 3, need: 4 }));
}

/// AC-4: the bits of the trait's results on every target.
#[test]
fn output_bits() {
    let mut h = Sha256Hasher::new();
    for (c, r) in results().iter().filter(|(c, _)| c.has("width") && c.n() < 10_000) {
        let m = r.as_ref().unwrap();
        let got = SphereMz.fit(&PointsView::new(&c.xyz, None).unwrap(), &params(), Some(SEED)).unwrap();
        assert_eq!(got.feature, m.feature);
        h.update(&encode(&got).unwrap());
        h.update(m.certificate.as_ref().unwrap().digest().as_str().as_bytes());
    }
    assert_eq!(h.finish(), "sha256:e2d015d5dff81893c5ea4be678bbcb964e1ab8150529be291613b0d7f3355826");
}

#[test]
fn card_and_row() {
    let id = parse_card(include_str!("../cards/fit.sphere.mz@1.0.0.toml")).unwrap().id;
    assert_eq!(id, algorithm());
    assert!(check(&[algorithm()], &[id]).is_clean());
    let r = command_row().unwrap();
    r.validate().unwrap();
    assert_eq!(r.command.as_str(), "fit.mz_sphere@1");
    assert_eq!((r.side_effect, r.dry_run, r.determinism), (SideEffect::W2, SideEffect::R1, Determinism::D0));
}
