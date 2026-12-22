//! Acceptance criteria of the spec node KRN.LSQ.AXIS.TORUS that need no command. The expected tori are the
//! least-squares ones of the same rounded points from `fixtures/fit/make_axis_torus_fixtures.py` (60-digit
//! Decimal), with the propagated noise and hand-labelled refusals.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use std::collections::BTreeMap;
use std::f64::consts::TAU;

use fid_fit::contract::{encode, Fit, FitError, FitParams, FittedFeature, Method, PointsView, Weights};
use fid_fit::ls_torus::{fit_torus, to_fit_result, torus_command_row, TorusFit, TorusLs, TorusOptions};
use fid_kci::{check, parse_card};
use fid_solv::mstart::StartSummary;
use fid_testkit::Sha256Hasher;

const CASES: &str = include_str!("../../../fixtures/fit/axis-torus-v1/cases.txt");
/// Largest difference from the reference, metres, and radians times the major radius: both have the same sum
/// of squares to a rounding, and the solver stops when it no longer falls.
const TOL: f64 = 5e-12;

type Case = BTreeMap<String, String>;

fn cases() -> Vec<Case> {
    let mut out = vec![Case::new()];
    for line in CASES.lines().filter(|l| !l.starts_with('#')) {
        if line == "end" {
            out.push(Case::new());
            continue;
        }
        let (key, rest) = line.split_once(' ').unwrap();
        out.last_mut().unwrap().insert(key.to_string(), rest.to_string());
    }
    out.pop();
    out
}

fn hex(words: &str) -> Vec<f64> {
    words.split(' ').map(|w| f64::from_bits(u64::from_str_radix(w, 16).unwrap())).collect()
}

fn ls() -> FitParams {
    FitParams::new(Method::LeastSquares)
}

fn torus(c: &Case) -> Result<TorusFit, FitError> {
    let xyz = hex(&c["points"]);
    let given = |k: &str| c.get(k).map(|r| hex(r)[0]);
    let options = TorusOptions { major_r: given("major"), minor_r: given("minor"), ..Default::default() };
    fit_torus(&PointsView::new(&xyz, None).unwrap(), &ls(), &options, Some(4))
}

fn norm(x: [f64; 3]) -> f64 {
    x.iter().map(|x| x * x).sum::<f64>().sqrt()
}

/// The parts of `w` along and across the unit vector `n`.
fn split(w: [f64; 3], n: &[f64]) -> (f64, f64) {
    let along: f64 = w.iter().zip(n).map(|(a, b)| a * b).sum();
    (along.abs(), norm(std::array::from_fn(|k| w[k] - along * n[k])))
}

#[test]
fn ac1_and_ac3_against_the_reference() {
    let (mut good, mut refused) = (0, 0);
    for c in cases() {
        let name = &c["case"];
        let got = torus(&c);
        match c["expect"].as_str() {
            "ok" => {}
            "r_over_R" => {
                let e = got.unwrap_err();
                assert!(matches!(e, FitError::IllConditionedMeasure { measure: "r_over_R", .. }), "{name}: {e}");
                refused += 1;
                continue;
            }
            code => {
                assert_eq!(got.unwrap_err().code(), code, "{name}");
                refused += 1;
                continue;
            }
        }
        let m = got.unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(!m.local_optimum_only && !m.weak_axis, "{name}: {:?}", m.per_start);
        let r = hex(&c["ref"]);
        // A place 100 m away has a rounding of its own.
        let tol = TOL + 1e-12 * r.iter().fold(0.0, |a: f64, b| a.max(b.abs()));
        let to = |w: &[f64]| std::array::from_fn(|k| m.centre[k] - w[k]);
        assert!(norm(to(&r)) < tol, "{name}: centre {:e}", norm(to(&r)));
        assert!(split(m.axis, &r[3..6]).1 * m.major_r < tol, "{name}: axis");
        assert!((m.major_r - r[6]).abs() < tol && (m.minor_r - r[7]).abs() < tol, "{name}: radii");
        assert!((m.result.stats.rms - r[8]).abs() < 1e-14 + 1e-3 * tol, "{name}: rms");
        // AC-1: within three standard deviations of what was planted.
        let (t, s) = (hex(&c["truth"]), hex(&c["sigma"]));
        let (along, across) = split(to(&t), &t[3..6]);
        assert!(split(m.axis, &t[3..6]).1 <= 3.0 * s[0] && across <= 3.0 * s[1] && along <= 3.0 * s[2], "{name}");
        assert!((m.major_r - t[6]).abs() <= 3.0 * s[3] && (m.minor_r - t[7]).abs() <= 3.0 * s[4], "{name}");
        // The reported uncertainties are those of the reference, for the noise that there is.
        let u = &m.uncertainty;
        let k = u.sigma_m / 1e-6;
        for (got, want) in [(u.axis_rad, s[0]), (u.centre_m[0], s[1]), (u.centre_m[1], s[2])] {
            assert!((got / k / want - 1.0).abs() < 0.02, "{name}: {got} {want}");
        }
        for (got, want) in [(u.major_m, s[3]), (u.minor_m, s[4])] {
            assert!(got.map_or(want == 0.0, |u| (u / k / want - 1.0).abs() < 0.02), "{name}: {got:?} {want}");
        }
        // A given radius stays, bit for bit.
        assert!(c.get("major").is_none_or(|r| hex(r)[0] == m.major_r));
        assert!(c.get("minor").is_none_or(|r| hex(r)[0] == m.minor_r));
        // REQ-004: the starts and what each of them gave.
        assert!(m.starts.len() == 8 && m.per_start.len() == 8 && m.param_names.len() == m.starts[0].len());
        assert!(matches!(m.per_start[m.best_index as usize], StartSummary::Converged { .. }));
        good += 1;
    }
    assert_eq!((good, refused), (13, 4));
}

/// The distance of a point from a torus by its nearest point, for the residuals.
#[test]
fn residuals_are_distances() {
    for c in cases().iter().filter(|c| c["expect"] == "ok") {
        let m = torus(c).unwrap();
        for (q, e) in hex(&c["points"]).chunks_exact(3).zip(&m.result.residuals) {
            let w: [f64; 3] = std::array::from_fn(|k| q[k] - m.centre[k]);
            let (along, across) = split(w, &m.axis);
            let want = (across - m.major_r).hypot(along) - m.minor_r;
            assert!((e - want).abs() < 1e-13, "{}: {e} {want}", c["case"]);
        }
    }
}

fn random(seed: u64) -> impl FnMut() -> f64 {
    let mut x = seed | 1;
    move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Points of a torus about z: `arc` of the tube's section from `from`, `sweep` about the axis, in turns.
fn points(
    n: usize,
    (major, minor): (f64, f64),
    (from, arc): (f64, f64),
    sweep: f64,
    noise: f64,
    u: &mut impl FnMut() -> f64,
) -> Vec<f64> {
    (0..n)
        .flat_map(|_| {
            let (a, b, r) = (TAU * sweep * u(), TAU * (from + arc * u()), minor + noise * (2.0 * u() - 1.0));
            let rho = major + r * b.cos();
            [rho * a.cos(), rho * a.sin(), r * b.sin()]
        })
        .collect()
}

/// Fillets: a quarter of the tube, inside and outside, on shafts and in bores, whole and partial sweeps.
#[test]
fn quarter_tubes() {
    let mut u = random(31);
    let (mut fits, mut flagged) = (0, 0);
    for k in 0..24 {
        let major = 0.005 * 40f64.powf(u());
        let minor = 0.0005 * (0.6 * major / 0.0005).min(40.0).powf(u());
        let p = points(250, (major, minor), (u(), 0.25), if k % 2 == 0 { 1.0 } else { 0.4 }, 1e-6, &mut u);
        let m = fit_torus(&PointsView::new(&p, None).unwrap(), &ls(), &TorusOptions::default(), None).unwrap();
        let s = m.uncertainty.minor_m.unwrap();
        assert!((m.minor_r - minor).abs() < 5.0 * s && m.result.stats.rms < 7e-7, "{k}: {} {minor} {s}", m.minor_r);
        flagged += u32::from(m.local_optimum_only);
        fits += 1;
    }
    assert_eq!((fits, flagged), (24, 0));
}

#[test]
fn refusals() {
    let mut u = random(32);
    let p = points(200, (0.03, 0.005), (0.0, 1.0), 1.0, 1e-6, &mut u);
    let pts = PointsView::new(&p, None).unwrap();
    let mut weights = ls();
    weights.weights = Weights::PerPoint(vec![1.0; 200]);
    for params in [&FitParams::new(Method::MinimumZone), &weights] {
        assert_eq!(fit_torus(&pts, params, &TorusOptions::default(), None).unwrap_err().code(), "invalid_params");
    }
    let none = TorusOptions::default();
    for (options, field) in [
        (TorusOptions { major_r: Some(0.0), ..none }, "torus.major_r"),
        (TorusOptions { minor_r: Some(f64::NAN), ..none }, "torus.minor_r"),
        (TorusOptions { major_r: Some(1.0), minor_r: Some(1.0), ..none }, "torus.radii"),
        (TorusOptions { max_axis_u_rad: 0.0, ..none }, "torus.max_axis_u_rad"),
    ] {
        assert_eq!(fit_torus(&pts, &ls(), &options, None).unwrap_err(), FitError::InvalidParams { field });
    }
    let few = PointsView::new(&p[..18], None).unwrap();
    assert_eq!(fit_torus(&few, &ls(), &none, None).unwrap_err().code(), "too_few_points");
    // The threshold is that of the call.
    let half = points(200, (0.03, 0.005), (0.0, 0.5), 1.0, 1e-6, &mut u);
    let half = PointsView::new(&half, None).unwrap();
    let mut need = ls();
    need.thresholds.min_coverage = 3.5;
    let e = fit_torus(&half, &need, &none, None).unwrap_err();
    assert!(matches!(e, FitError::InsufficientCoverage { need, .. } if need == 3.5), "{e}");
    assert!(fit_torus(&half, &ls(), &none, None).is_ok());
    // A short sweep with much noise does not hold the axis: the fit says so and the trait refuses it.
    let short = points(60, (0.03, 0.005), (0.1, 0.4), 0.06, 3e-5, &mut u);
    let short = PointsView::new(&short, None).unwrap();
    match fit_torus(&short, &ls(), &none, None) {
        Ok(m) => {
            assert!(m.weak_axis || m.local_optimum_only, "{:?}", m.uncertainty);
            assert!(TorusLs.fit(&short, &ls(), None).is_err());
        }
        Err(e) => assert!(matches!(e.code(), "ill_conditioned" | "multi_start" | "insufficient_coverage"), "{e}"),
    }
    // Points without any torus are refused or marked, never given as one.
    for k in 0..6 {
        let blob: Vec<f64> = (0..150).flat_map(|_| [u(), u(), 0.2 * u()]).collect();
        let e = TorusLs.fit(&PointsView::new(&blob, None).unwrap(), &ls(), None);
        assert!(e.is_err(), "{k}: {:?}", e.map(|r| (r.feature, r.stats)));
    }
}

#[test]
fn card_row_and_bits() {
    torus_command_row().unwrap().validate().unwrap();
    let card = parse_card(include_str!("../cards/fit.torus.ls@1.0.0.toml")).unwrap();
    assert!(check(&[TorusLs.algorithm_id()], &[card.id]).is_clean());
    // The same bits on x86-64, ARM64 and wasm32.
    let mut h = Sha256Hasher::new();
    for c in cases().iter().filter(|c| c["expect"] == "ok") {
        let r = to_fit_result(torus(c).unwrap()).unwrap();
        assert!(matches!(r.feature, FittedFeature::Torus { .. }));
        h.update(&encode(&r).unwrap());
    }
    assert_eq!(h.finish(), "sha256:16e63e853fe3e61fc3dbe4edbc07dcd8079747ff15792de56f9bfb43087c0333");
}

/// `cargo test --release -p fid-fit --test ls_torus -- --ignored --nocapture`
#[test]
#[ignore]
fn time() {
    let mut u = random(33);
    for n in [1_000, 10_000, 100_000] {
        let p = points(n, (0.03, 0.005), (0.0, 0.25), 1.0, 1e-6, &mut u);
        let t = std::time::Instant::now();
        let m = fit_torus(&PointsView::new(&p, None).unwrap(), &ls(), &TorusOptions::default(), None).unwrap();
        eprintln!("{n}: {:?}, {:?}", t.elapsed(), m.uncertainty);
        assert!((m.minor_r - 0.005).abs() < 5.0 * m.uncertainty.minor_m.unwrap() && !m.local_optimum_only);
    }
}
