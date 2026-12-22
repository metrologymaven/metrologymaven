//! Acceptance criteria of the spec node KRN.LSQ.CURVE.SPLINE that need no command. The expected curves are
//! those of the least sum for the same rounded points from `fixtures/fit/make_spline_fixtures.py` (60-digit
//! Decimal), with the propagated noise.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use std::collections::BTreeMap;
use std::f64::consts::TAU;

use fid_fit::contract::{encode, Constraint, Fit, FitError, FitParams, Method, PointsView};
use fid_fit::ls_spline::{fit_spline, spline_command_row, KnotRule, SplineFit, SplineLs, SplineOptions};
use fid_kci::{check, parse_card};
use fid_testkit::Sha256Hasher;

const CASES: &str = include_str!("../../../fixtures/fit/spline-v1/cases.txt");

type Case = BTreeMap<String, String>;
type V3 = [f64; 3];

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

fn threes(x: &[f64]) -> Vec<V3> {
    x.chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect()
}

fn ls() -> FitParams {
    FitParams::new(Method::LeastSquares)
}

fn rule(c: &Case) -> KnotRule {
    match c["rule"].split_once(' ').unwrap() {
        ("uniform", n) => KnotRule::Uniform(n.parse().unwrap()),
        ("averaging", n) => KnotRule::Averaging(n.parse().unwrap()),
        (_, t) => KnotRule::Explicit(hex(t)),
    }
}

fn spline(c: &Case, passes: u32) -> Result<SplineFit, FitError> {
    let options = SplineOptions::new(c["degree"].parse().unwrap(), rule(c), hex(&c["lambda"])[0], passes);
    let mut params = ls();
    if let Some(w) = c.get("plane") {
        let w = threes(&hex(w));
        params.constraints.push(Constraint::ProjectionPlane { p: w[0], n: w[1] });
    }
    fit_spline(&PointsView::new(&hex(&c["points"]), None).unwrap(), &params, &options)
}

fn dist(a: V3, b: V3) -> f64 {
    (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f64>().sqrt()
}

/// AC-1: the curve of the reference, its control points within three standard deviations of the planted ones,
/// and no residual above 5 um.
#[test]
fn ac1_against_the_reference() {
    for c in cases() {
        let name = &c["case"];
        let m = spline(&c, 40).unwrap_or_else(|e| panic!("{name}: {e}"));
        let (r, t, s) = (threes(&hex(&c["ref"])), threes(&hex(&c["truth"])), hex(&c["sigma"]));
        assert_eq!(m.control.len(), r.len(), "{name}");
        for (a, b) in m.knots.iter().zip(hex(&c["knots"])) {
            assert!((a - b).abs() < 1e-14, "{name}: {a} {b}");
        }
        for (i, v) in m.control.iter().enumerate() {
            assert!(
                dist(*v, r[i]) <= 1e-5 * s[i] + 1e-14 * (1.0 + 1e2 * v[0].abs()),
                "{name} {i}: {:e} {:e}",
                dist(*v, r[i]),
                s[i]
            );
            if hex(&c["lambda"])[0] == 0.0 {
                assert!(dist(*v, t[i]) <= 3.0 * s[i], "{name} {i}");
            }
        }
        let n = hex(&c["numbers"]);
        assert!((m.result.stats.rms / n[0] - 1.0).abs() < 1e-2, "{name}: rms {:e} {:e}", m.result.stats.rms, n[0]);
        assert!((m.bending_m * m.bending_m / n[1] - 1.0).abs() < 1e-6, "{name}: bending {:e} {:e}", m.bending_m, n[1]);
        assert!(m.result.stats.max < 5e-6, "{name}: {:e}", m.result.stats.max);
    }
}

/// `cargo test --release -p fid-fit --test ls_spline time -- --ignored --nocapture`
#[test]
#[ignore = "timing"]
fn time() {
    for (n, k, passes) in [(1000, 10, 5), (100_000, 196, 3), (1_000_000, 196, 3)] {
        let p: Vec<f64> = (0..n)
            .map(|i| f64::from(i) / f64::from(n) * 60.0)
            .flat_map(|a| [0.05 * a.cos(), 0.05 * a.sin(), 0.003 * a + 1e-6 * (a * 1e4).sin()])
            .collect();
        let t = std::time::Instant::now();
        let o = SplineOptions::new(3, KnotRule::Uniform(k), 0.0, passes);
        let m = fit_spline(&PointsView::new(&p, None).unwrap(), &ls(), &o).unwrap();
        println!("{n} points, {k} knots: {:?}, {} passes, rms {:e}", t.elapsed(), m.passes_used, m.result.stats.rms);
    }
}

fn run(p: &[V3], o: &SplineOptions) -> Result<SplineFit, FitError> {
    let xyz: Vec<f64> = p.iter().flatten().copied().collect();
    fit_spline(&PointsView::new(&xyz, None).unwrap(), &ls(), o)
}

/// Seeded noise, even in [-1, 1].
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 52) as f64 - 1.0
    }
}

/// `n` points of a wave of 100 mm with the noise `s`.
fn wave(n: usize, s: f64) -> Vec<V3> {
    let mut rng = Rng(41);
    (0..n)
        .map(|i| i as f64 / (n - 1) as f64)
        .map(|x| [0.1 * x, 0.01 * (9.0 * x).sin(), 0.005 * (4.0 * x).cos()].map(|x| x + s * rng.next()))
        .collect()
}

/// The point of the curve and its derivative, by de Boor's scheme on the fitted numbers alone.
fn curve(m: &SplineFit, u: f64) -> (V3, V3) {
    let (p, t) = (m.degree, &m.knots);
    let k = (p..m.control.len()).rev().find(|k| t[*k] <= u && t[*k] < t[k + 1]).unwrap();
    let mut d: Vec<V3> = m.control[k - p..=k].to_vec();
    let mut slope = [0.0; 3];
    for r in 1..=p {
        if r == p {
            slope = [0, 1, 2].map(|c| p as f64 * (d[p][c] - d[p - 1][c]) / (t[k + 1] - t[k]));
        }
        for j in (r..=p).rev() {
            let a = (u - t[k - p + j]) / (t[k + 1 + j - r] - t[k - p + j]);
            d[j] = [0, 1, 2].map(|c| (1.0 - a) * d[j - 1][c] + a * d[j][c]);
        }
    }
    (d[p], slope)
}

/// REQ-003: each residual is the distance from the foot, which is square to the curve, and on a smooth curve no
/// other place is nearer.
#[test]
fn residuals_are_distances_from_feet() {
    let p = wave(400, 2e-5);
    for degree in 1..=5 {
        for passes in [0, 1, 4] {
            let m = run(&p, &SplineOptions::new(degree, KnotRule::Averaging(9), 0.0, passes)).unwrap();
            let some: Vec<V3> = (0..=4000).map(|k| curve(&m, f64::from(k) / 4000.0).0).collect();
            for ((q, u), r) in p.iter().zip(&m.parameters).zip(&m.result.residuals) {
                let (s, d) = curve(&m, *u);
                assert!((dist(*q, s) - r).abs() < 1e-14, "{degree} {passes}");
                let along =
                    (0..3).map(|k| (q[k] - s[k]) * d[k]).sum::<f64>() / d.iter().map(|x| x * x).sum::<f64>().sqrt();
                // At a corner of a polygon and beyond an end the nearest place has no square foot.
                let corner = degree == 1 && m.knots.iter().any(|t| (t - u).abs() < 1e-9);
                assert!(along.abs() <= 1e-12 || *u == 0.0 || *u == 1.0 || corner, "{degree} {passes}: {along:e} {u}");
                let nearest = some.iter().map(|s| dist(*q, *s)).fold(f64::INFINITY, f64::min);
                assert!(*r <= nearest + 1e-12 || degree == 1, "{degree} {passes}: {r:e} {nearest:e}");
            }
        }
    }
}

/// AC-2: more smoothing, less bending, and never a smaller sum of squares.
#[test]
fn smoothing_takes_bending_away() {
    let mut all: Vec<(String, Vec<V3>, u32, KnotRule)> = cases()
        .iter()
        .map(|c| (c["case"].clone(), threes(&hex(&c["points"])), c["degree"].parse().unwrap(), rule(c)))
        .collect();
    all.push(("wave".into(), wave(300, 1e-5), 3, KnotRule::Averaging(20)));
    for (name, p, degree, rule) in all {
        let (mut bending, mut squares) = (f64::INFINITY, 0.0);
        for lambda in [0.0, 1e-13, 1e-12, 1e-11, 1e-10, 1e-9, 1e-8, 1e-7, 1e-6] {
            let m = run(&p, &SplineOptions::new(degree, rule.clone(), lambda, 60)).unwrap();
            let s = m.result.stats.rms;
            assert!(m.bending_m < bending, "{name} {lambda:e}: {:e} {bending:e}", m.bending_m);
            assert!(s >= squares * (1.0 - 1e-6), "{name} {lambda:e}: {s:e} {squares:e}");
            (bending, squares) = (m.bending_m, s);
        }
    }
}

/// REQ-002, REQ-004 and AC-3.
#[test]
fn refusals() {
    let p = wave(200, 1e-6);
    let good = SplineOptions::new(3, KnotRule::Uniform(5), 0.0, 3);
    for (o, field) in [
        (SplineOptions { degree: None, ..good.clone() }, "spline.degree"),
        (SplineOptions { degree: Some(0), ..good.clone() }, "spline.degree"),
        (SplineOptions { degree: Some(6), ..good.clone() }, "spline.degree"),
        (SplineOptions { knots: None, ..good.clone() }, "spline.knots"),
        (SplineOptions { knots: Some(KnotRule::Uniform(1001)), ..good.clone() }, "spline.knots"),
        (SplineOptions { knots: Some(KnotRule::Explicit(vec![0.0, 0.5])), ..good.clone() }, "spline.knots"),
        (SplineOptions { knots: Some(KnotRule::Explicit(vec![0.5, 0.4])), ..good.clone() }, "spline.knots"),
        (SplineOptions { knots: Some(KnotRule::Explicit(vec![0.5; 4])), ..good.clone() }, "spline.knots"),
        (SplineOptions { knots: Some(KnotRule::Explicit(vec![f64::NAN])), ..good.clone() }, "spline.knots"),
        (SplineOptions { lambda: None, ..good.clone() }, "spline.lambda"),
        (SplineOptions { lambda: Some(-1.0), ..good.clone() }, "spline.lambda"),
        (SplineOptions { lambda: Some(f64::NAN), ..good.clone() }, "spline.lambda"),
        (SplineOptions { degree: Some(1), lambda: Some(1e-9), ..good.clone() }, "spline.lambda"),
        (SplineOptions { passes: None, ..good.clone() }, "spline.passes"),
        (SplineOptions { passes: Some(101), ..good.clone() }, "spline.passes"),
        (SplineOptions { order_tol_m: -1.0, ..good.clone() }, "spline.order_tol_m"),
    ] {
        assert_eq!(run(&p, &o).unwrap_err(), FitError::InvalidParams { field });
    }
    // Two points between the knots 0.5 and 0.51.
    let e = run(&p, &SplineOptions { knots: Some(KnotRule::Explicit(vec![0.5, 0.51])), ..good.clone() }).unwrap_err();
    assert!(matches!(e, FitError::UnderSampled { segment: 1, required: 4, actual } if actual < 4), "{e}");
    let e = run(&p[..23], &good).unwrap_err();
    assert_eq!(e, FitError::TooFewPoints { n: 23, need: 24 });
    assert_eq!(run(&[[1.0; 3]; 40], &good).unwrap_err().code(), "collinear");
    // Two points in each other's place.
    for (i, j) in [(20, 150), (3, 100), (99, 180), (60, 75)] {
        let mut mixed = p.clone();
        mixed.swap(i, j);
        for (rule, passes) in [(KnotRule::Uniform(5), 0), (KnotRule::Averaging(8), 5), (KnotRule::Uniform(0), 20)] {
            let got = run(&mixed, &SplineOptions::new(3, rule.clone(), 0.0, passes));
            assert_eq!(got.map(|m| m.result.stats).unwrap_err().code(), "not_ordered", "{i} {j} {rule:?} {passes}");
        }
    }
}

/// Shapes with a trap: a straight line, a closed curve, one that crosses itself, repeated points, a corner, and
/// too few knots by far.
#[test]
fn odd_curves() {
    let mut rng = Rng(3);
    let mut noisy = |f: &dyn Fn(f64) -> V3, n: usize, s: f64| -> Vec<V3> {
        (0..n).map(|i| f(i as f64 / (n - 1) as f64).map(|x| x + s * rng.next())).collect()
    };
    let o = |k, passes| SplineOptions::new(3, KnotRule::Averaging(k), 0.0, passes);
    let straight = noisy(&|x| [0.1 * x, 0.05 * x, 0.0], 300, 2e-6);
    let m = run(&straight, &o(10, 50)).unwrap();
    assert!(m.result.stats.max < 4e-6);
    // The control points stay in their order along it.
    assert!(m.control.windows(2).all(|w| w[1][0] > w[0][0]), "{:?}", m.control);
    let circle = noisy(&|x| [0.05 * (TAU * x).cos(), 0.05 * (TAU * x).sin(), 0.0], 500, 2e-6);
    assert!(run(&circle, &o(20, 10)).unwrap().result.stats.max < 5e-6);
    let eight = noisy(&|x| [0.05 * (TAU * x).sin(), 0.05 * (2.0 * TAU * x).sin(), 0.0], 1000, 2e-6);
    let m = run(&eight, &o(40, 10)).unwrap();
    assert!(m.result.stats.max < 7e-6, "{:?} {}", m.result.stats, m.passes_used);
    let mut twice = noisy(&|x| [0.1 * x, 0.02 * (3.0 * x).sin(), 0.0], 200, 2e-6);
    for i in (0..200).rev().step_by(7) {
        twice.insert(i, twice[i]);
    }
    assert!(run(&twice, &o(4, 10)).unwrap().result.stats.max < 5e-6);
    // A corner of a contour costs the curve some, and it says so in its residuals.
    let corner = noisy(&|x| if x < 0.5 { [0.1 * x, 0.0, 0.0] } else { [0.05, 0.1 * (x - 0.5), 0.0] }, 400, 1e-6);
    let m = run(&corner, &o(15, 10)).unwrap();
    assert!(m.result.stats.max > 2e-5 && m.result.stats.max < 1e-3, "{:e}", m.result.stats.max);
    let turns = noisy(&|x| [0.05 * (60.0 * x).cos(), 0.05 * (60.0 * x).sin(), 0.2 * x], 1000, 1e-6);
    let m = run(&turns, &o(3, 5));
    assert!(m.as_ref().map_or(true, |m| m.result.stats.rms > 0.01), "{:?}", m.map(|m| m.result.stats));
}

/// Shifted, turned and scaled points give the shifted, turned and scaled curve, and the same call the same bits.
#[test]
fn it_goes_with_the_points() {
    let p = wave(300, 2e-6);
    let o = SplineOptions::new(3, KnotRule::Averaging(8), 1e-12, 30);
    let m = run(&p, &o).unwrap();
    assert_eq!(run(&p, &o).unwrap(), m);
    let moved = |p: V3| [3.0 + 2.0 * (0.6 * p[0] + 0.8 * p[2]), 2.0 * p[1] - 5.0, 2.0 * (0.6 * p[2] - 0.8 * p[0])];
    let far: Vec<V3> = p.iter().map(|p| moved(*p)).collect();
    let f = run(&far, &o).unwrap();
    for (a, b) in m.control.iter().zip(&f.control) {
        assert!(dist(moved(*a), *b) < 1e-9, "{:e}", dist(moved(*a), *b));
    }
    assert!((f.bending_m / m.bending_m / 2.0 - 1.0).abs() < 1e-6);
}

#[test]
fn card_row_and_bits() {
    spline_command_row().unwrap().validate().unwrap();
    let fit = SplineLs { options: SplineOptions::new(3, KnotRule::Uniform(3), 0.0, 3) };
    let card = parse_card(include_str!("../cards/fit.spline.ls@1.0.0.toml")).unwrap();
    assert!(check(&[fit.algorithm_id()], &[card.id]).is_clean());
    // The same bits on x86-64, ARM64 and wasm32.
    let mut h = Sha256Hasher::new();
    for c in cases() {
        h.update(&encode(&spline(&c, 40).unwrap().result).unwrap());
    }
    assert_eq!(h.finish(), "sha256:68d2a8b0367a5908677729ad343177c938df77ff41f7519c3d61290141c46142");
}
