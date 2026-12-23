//! Acceptance criteria of the spec node KRN.LSQ.CURVE.POLY that need no command. The expected polylines are the
//! least-squares ones of the same rounded points from `fixtures/fit/make_poly_fixtures.py` (60-digit Decimal),
//! with the propagated noise.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use std::collections::BTreeMap;
use std::sync::atomic::Ordering::Relaxed;

use fid_fit::contract::{encode, Constraint, Fit, FitError, FitParams, Method, PointsView, Weights};
use fid_fit::ls_poly::{fit_polyline, polyline_command_row, PolyFit, PolyOptions, PolylineLs};
use fid_kci::{check, parse_card};
use fid_testkit::Sha256Hasher;

const CASES: &str = include_str!("../../../fixtures/fit/poly-v1/cases.txt");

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

fn poly(c: &Case) -> Result<PolyFit, FitError> {
    let end = |key: &str| c.get(key).map(|w| threes(&hex(w))[0]);
    let options =
        PolyOptions { first: end("first"), last: end("last"), ..PolyOptions::new(c["vertices"].parse().unwrap()) };
    let mut params = ls();
    if let Some(w) = c.get("plane") {
        let w = threes(&hex(w));
        params.constraints.push(Constraint::ProjectionPlane { p: w[0], n: w[1] });
    }
    fit_polyline(&PointsView::new(&hex(&c["points"]), None).unwrap(), &params, &options)
}

fn dist(a: V3, b: V3) -> f64 {
    (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f64>().sqrt()
}

/// AC-1 and AC-2: the least-squares polyline of the reference, within three standard deviations of what was
/// planted; and none for points in disorder.
#[test]
fn ac1_and_ac2_against_the_reference() {
    let (mut good, mut refused) = (0, 0);
    for c in cases() {
        let name = &c["case"];
        let got = poly(&c);
        if c["expect"] != "ok" {
            let e = got.unwrap_err();
            assert_eq!(e.code(), c["expect"], "{name}: {e}");
            refused += 1;
            continue;
        }
        let m = got.unwrap_or_else(|e| panic!("{name}: {e}"));
        let (r, t, s) = (threes(&hex(&c["ref"])), threes(&hex(&c["truth"])), hex(&c["sigma"]));
        assert_eq!(m.vertices.len(), r.len(), "{name}");
        for (i, v) in m.vertices.iter().enumerate() {
            assert!(dist(*v, r[i]) <= 1e-6 * s[i] + 1e-14 * (1.0 + v[0].abs()), "{name} {i}: {:e}", dist(*v, r[i]));
            assert!(dist(*v, t[i]) <= 3.0 * s[i] + 1e-14, "{name} {i}");
            // The reported uncertainty is that of the reference for the noise that there is.
            assert!(
                (m.uncertainty_m[i] / m.sigma_m * 2e-6 - s[i]).abs() <= 0.05 * s[i] + 1e-18,
                "{name} {i}: {:e} {:e}",
                m.uncertainty_m[i] / m.sigma_m * 2e-6,
                s[i]
            );
        }
        assert!((m.result.stats.rms - hex(&c["rms"])[0]).abs() < 1e-13, "{name}: rms");
        assert!((m.sigma_m / 2e-6 - 1.0).abs() < 0.35, "{name}: {:e}", m.sigma_m);
        good += 1;
    }
    assert_eq!((good, refused), (13, 5));
}

fn view(p: &[V3]) -> Vec<f64> {
    p.iter().flatten().copied().collect()
}

fn run(p: &[V3], options: &PolyOptions) -> Result<PolyFit, FitError> {
    fit_polyline(&PointsView::new(&view(p), None).unwrap(), &ls(), options)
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

/// `each` points along each side of `v`, with noise of the size `s`.
fn along(v: &[V3], each: usize, s: f64) -> Vec<V3> {
    let mut rng = Rng(77);
    let mut out = Vec::new();
    for w in v.windows(2) {
        for i in 0..each {
            let t = (i as f64 + 0.5) / each as f64;
            out.push([0, 1, 2].map(|k| w[0][k] + t * (w[1][k] - w[0][k]) + s * rng.next()));
        }
    }
    out
}

/// A staircase of `k` vertices: right, up, right, up.
fn stairs(k: usize, step: f64) -> Vec<V3> {
    (0..k).map(|i| [step * i.div_ceil(2) as f64, step * (i / 2) as f64, 0.01]).collect()
}

/// REQ-002 and REQ-001: each point belongs to its nearest segment, the residuals and the statistics are those
/// distances, and no vertex can be moved to lower the sum.
#[test]
fn the_result_is_a_minimum() {
    let near = |p: V3, a: V3, b: V3| {
        let e: V3 = [0, 1, 2].map(|k| b[k] - a[k]);
        let t = (0..3).map(|k| (p[k] - a[k]) * e[k]).sum::<f64>() / e.iter().map(|x| x * x).sum::<f64>();
        dist(p, [0, 1, 2].map(|k| a[k] + t.clamp(0.0, 1.0) * e[k]))
    };
    let all = |p: V3, v: &[V3]| -> Vec<f64> { v.windows(2).map(|w| near(p, w[0], w[1])).collect() };
    let mut rng = Rng(5);
    for (k, each, noise) in [(2, 30, 1e-4), (4, 12, 1e-4), (9, 20, 3e-4), (12, 6, 1e-5)] {
        let p = along(&stairs(k, 0.01), each, noise);
        let m = run(&p, &PolyOptions { order_tol_m: 2e-3, ..PolyOptions::new(k) }).unwrap();
        let mut parts = vec![(0usize, 0.0f64, 0.0f64); k - 1];
        for (i, q) in p.iter().enumerate() {
            let d = all(*q, &m.vertices);
            let best = d.iter().copied().fold(f64::INFINITY, f64::min);
            assert!((m.result.residuals[i] - best).abs() < 1e-15 && (d[m.segment_of[i]] - best).abs() < 1e-15);
            let s = &mut parts[m.segment_of[i]];
            *s = (s.0 + 1, s.1 + best * best, s.2.max(best));
        }
        for (s, want) in m.segments.iter().zip(&parts) {
            assert!(s.n == want.0 && (s.max - want.2).abs() < 1e-15);
            assert!((s.rms - (want.1 / want.0 as f64).sqrt()).abs() < 1e-15);
        }
        let sum =
            |v: &[V3]| p.iter().map(|q| all(*q, v).into_iter().fold(f64::INFINITY, f64::min).powi(2)).sum::<f64>();
        let least = sum(&m.vertices);
        for size in [1e-7, 1e-6, 1e-5, 1e-4] {
            for _ in 0..50 {
                let v: Vec<V3> = m.vertices.iter().map(|v| v.map(|x| x + size * rng.next())).collect();
                assert!(sum(&v) >= least * (1.0 - 1e-12), "{k} {size}");
            }
        }
    }
}

/// The same bits again, and for the points in the other direction the same polyline backwards; shifted, turned
/// and scaled points give the shifted, turned and scaled one.
#[test]
fn it_goes_with_the_points() {
    let p = along(&stairs(7, 0.02), 15, 2e-6);
    let options = PolyOptions::new(7);
    let m = run(&p, &options).unwrap();
    assert_eq!(run(&p, &options).unwrap(), m);
    let back: Vec<V3> = p.iter().rev().copied().collect();
    let b = run(&back, &options).unwrap();
    for (v, w) in m.vertices.iter().zip(b.vertices.iter().rev()) {
        assert!(dist(*v, *w) < 1e-12);
    }
    // A turn by the angle of 3, 4, 5 about y.
    let moved = |p: V3| [3.0 + 2.0 * (0.6 * p[0] + 0.8 * p[2]), 2.0 * p[1] - 5.0, 2.0 * (0.6 * p[2] - 0.8 * p[0])];
    let far: Vec<V3> = p.iter().map(|p| moved(*p)).collect();
    let f = run(&far, &options).unwrap();
    for (v, w) in m.vertices.iter().zip(&f.vertices) {
        assert!(dist(moved(*v), *w) < 1e-12);
    }
    assert!((f.sigma_m / m.sigma_m - 2.0).abs() < 1e-6);
}

/// AC-3 and the other refusals.
#[test]
fn refusals() {
    let p = along(&stairs(5, 0.02), 10, 2e-6);
    let code = |p: &[V3], o: PolyOptions| run(p, &o).unwrap_err();
    for k in [21, 25, 40, 41, 1000] {
        let e = code(&p, PolyOptions::new(k));
        // Of 40 points 21 vertices leave two for the last segment, which needs four for its two vertices.
        let (at, least, left) = if k == 21 { (19, 4, 2) } else { (20, 2, 0) };
        assert_eq!(e, FitError::UnderSampled { segment: at, required: least, actual: left }, "{k}");
    }
    let one = PolyOptions::new(5);
    for (o, field) in [
        (PolyOptions::new(1), "polyline.vertices"),
        (PolyOptions::new(1025), "polyline.vertices"),
        (PolyOptions { first: Some([0.0, f64::NAN, 0.0]), ..one }, "polyline.first"),
        (PolyOptions { last: Some([f64::INFINITY, 0.0, 0.0]), ..one }, "polyline.last"),
        (PolyOptions { first: Some([1e6, 0.0, 0.0]), ..one }, "polyline.first"),
        (PolyOptions { last: Some([0.0, -1e308, 0.0]), ..one }, "polyline.last"),
        (PolyOptions { first: Some([0.1; 3]), last: Some([0.1; 3]), ..PolyOptions::new(2) }, "polyline.last"),
        (PolyOptions { order_tol_m: -1.0, ..one }, "polyline.order_tol_m"),
        (PolyOptions { order_tol_m: f64::NAN, ..one }, "polyline.order_tol_m"),
    ] {
        assert_eq!(code(&p, o), FitError::InvalidParams { field });
    }
    // Three vertices on a straight line: the one between can be anywhere.
    let straight = along(&[[0.0; 3], [0.1, 0.0, 0.0]], 40, 2e-6);
    assert_eq!(code(&straight, PolyOptions::new(3)).code(), "ill_conditioned");
    let exact: Vec<V3> = (0..40).map(|i| [0.001 * f64::from(i), 0.0, 0.0]).collect();
    assert_eq!(code(&exact, PolyOptions::new(3)).code(), "ill_conditioned");
    assert_eq!(code(&[[1.0; 3]; 9], PolyOptions::new(2)).code(), "collinear");
    // The other methods and weights are not for it.
    let xyz = view(&p);
    let mut params = ls();
    params.weights = Weights::PerPoint(vec![1.0; p.len()]);
    let e = fit_polyline(&PointsView::new(&xyz, None).unwrap(), &params, &one).unwrap_err();
    assert_eq!(e, FitError::InvalidParams { field: "weights" });
}

/// A perfect profile, few points, and a smooth curve, on which the vertices could be elsewhere.
#[test]
fn other_curves() {
    let v = stairs(6, 0.02);
    let m = run(&along(&v, 8, 0.0), &PolyOptions::new(6)).unwrap();
    for (a, b) in m.vertices.iter().zip(&v).skip(1).take(4) {
        assert!(dist(*a, *b) < 1e-15);
    }
    assert!(m.result.stats.max < 1e-15 && !m.local_optimum_only);
    // The ends are at the outermost points and not at the corners of the plan, where no point is.
    assert!((m.vertices[0][0] - 0.02 / 16.0).abs() < 1e-15);

    let arc: Vec<V3> = (0..600).map(|i| f64::from(i) * 0.005).map(|a| [0.05 * a.cos(), 0.05 * a.sin(), 0.0]).collect();
    let mut before = f64::INFINITY;
    for k in [3, 5, 9, 17] {
        let m = run(&arc, &PolyOptions::new(k)).unwrap();
        // An arc cut into equal chords of the least mean square: a quarter of the error for half the length.
        let a = 0.005 * 599.0 / (k - 1) as f64;
        let height = 0.05 * (1.0 - (0.5 * a).cos());
        let rms = m.result.stats.rms;
        assert!(rms > 0.2 * height && rms < 0.4 * height, "{k}: {rms:e} {height:e}");
        assert!(rms < before);
        before = rms;
    }
}

/// `cargo test --release -p fid-fit --test ls_poly time -- --ignored --nocapture`
#[test]
#[ignore = "timing"]
fn time() {
    for (n, k) in [(1000, 5), (100_000, 100), (1_000_000, 100), (100_000, 1024)] {
        let p = along(&stairs(k, 0.02), n / (k - 1), 2e-6);
        let t = std::time::Instant::now();
        let m = run(&p, &PolyOptions::new(k)).unwrap();
        println!("{n} points, {k} vertices: {:?}, {} steps", t.elapsed(), m.result.diagnostics.iterations);
    }
}

/// Random zig-zags with segments of 3 to 23 mm, and 3 to 30 points on each: the planted vertices come back.
/// With two points far apart swapped there is no fit.
#[test]
fn random_profiles() {
    let mut rng = Rng(99);
    for (low, more) in [(3, 1), (4, 26)] {
        for trial in 0..60 {
            let k = 3 + (15.0 * (rng.next() + 1.0)) as usize;
            let (mut v, mut turn) = (vec![[0.0f64; 3]], 0.0f64);
            for j in 0..k - 1 {
                let bend = 0.75 + 0.45 * rng.next();
                turn += if j == 0 { 0.5 * bend } else { bend * if j % 2 == 0 { 1.0 } else { -1.0 } };
                let l = 0.013 + 0.01 * rng.next();
                v.push([v[j][0] + l * turn.cos(), v[j][1] + l * turn.sin(), 0.0]);
            }
            let mut p = Vec::new();
            for w in v.windows(2) {
                let n = low + (0.5 * f64::from(more) * (rng.next() + 1.0)) as usize;
                p.extend(along(w, n, 0.0).iter().map(|q| q.map(|x| x + 2e-6 * rng.next())));
            }
            let options = PolyOptions { order_tol_m: 1e-3, ..PolyOptions::new(k) };
            let m = run(&p, &options).unwrap_or_else(|e| panic!("{low} {trial}: {k} {e}"));
            for i in 1..k - 1 {
                assert!(dist(m.vertices[i], v[i]) < 6.0 * m.uncertainty_m[i], "{low} {trial}: {i} of {k}");
            }
            let n = p.len();
            p.swap(n / 5, n / 5 + n / 2);
            assert_eq!(run(&p, &options).unwrap_err().code(), "not_ordered", "{low} {trial}");
        }
    }
}

/// Segments with very different lengths and numbers of points, among them short ones with few points between long ones:
/// the planted polyline is found, or a better one.
#[test]
fn uneven_segments() {
    let mut rng = Rng(5);
    let misfit = |p: &[V3], v: &[V3]| {
        let far = |p: V3, a: V3, b: V3| {
            let (e, w): (V3, V3) = (std::array::from_fn(|i| b[i] - a[i]), std::array::from_fn(|i| p[i] - a[i]));
            let t = (w.iter().zip(&e).map(|(a, b)| a * b).sum::<f64>() / dist(a, b).powi(2)).clamp(0.0, 1.0);
            dist(w, e.map(|x| t * x)).powi(2)
        };
        let least = |p: &V3| v.windows(2).map(|w| far(*p, w[0], w[1])).fold(f64::INFINITY, f64::min);
        (p.iter().map(least).sum::<f64>() / p.len() as f64).sqrt()
    };
    // The step of half a millimetre with three points.
    let step = [[0.0; 3], [1.0, 0.0, 0.0], [1.0, 5e-4, 0.0], [2.0, 5e-4, 0.0], [2.0, 1.0, 0.0]];
    let mut all = Vec::new();
    for n in [100, 500, 1000] {
        all.push((step.to_vec(), vec![n, 3, n, n]));
    }
    // Lengths from 1 to 200 mm.
    for (k, low, more, count) in [(20, 20, 20, 30), (50, 20, 20, 30), (20, 8, 8, 30), (20, 5, 295, 10)] {
        for _ in 0..count {
            let (mut v, mut turn, mut per) = (vec![[0.0f64; 3]], 0.0f64, Vec::new());
            for j in 0..k - 1 {
                let before = turn;
                while (turn - before).abs() < 0.3 {
                    turn = 1.2 * rng.next();
                }
                let l = 1e-3 * 200f64.powf(0.5 * (rng.next() + 1.0));
                v.push([v[j][0] + l * turn.cos(), v[j][1] + l * turn.sin(), 0.0]);
                per.push(low + (0.5 * f64::from(more) * (rng.next() + 1.0)) as usize);
            }
            all.push((v, per));
        }
    }
    for (at, (v, per)) in all.iter().enumerate() {
        let mut p = Vec::new();
        for (w, n) in v.windows(2).zip(per) {
            p.extend(along(w, *n, 0.0).iter().map(|q| [q[0] + 2e-6 * rng.next(), q[1] + 2e-6 * rng.next(), 0.0]));
        }
        let m = run(&p, &PolyOptions::new(v.len())).unwrap_or_else(|e| panic!("{at}: {e}"));
        let planted = misfit(&p, v);
        assert!(m.result.stats.rms <= 1.001 * planted, "{at}: {:e} {planted:e}", m.result.stats.rms);
    }
}

/// Small steps back add up, a scan in the other direction does not match given ends, and points in no order at all are
/// refused before anything is solved.
#[test]
fn disorder() {
    let v = [[0.0; 3], [0.1, 0.0, 0.0]];
    let there = along(&v, 2000, 1e-6);
    let options = PolyOptions::new(2);
    assert!(run(&there, &options).unwrap().backward_m < 1e-4);
    // Out and back again, each step within the tolerance.
    let mut both = there.clone();
    both.extend(there.iter().rev());
    assert_eq!(run(&both, &options).unwrap_err().code(), "not_ordered");
    let turned = PolyOptions { first: Some(v[1]), last: Some(v[0]), ..options };
    assert_eq!(run(&there, &turned).unwrap_err().code(), "not_ordered");
    // Shuffled.
    let mut rng = Rng(3);
    let mut p = along(&stairs(300, 0.01), 60, 2e-6);
    for i in (1..p.len()).rev() {
        p.swap(i, (0.5 * (rng.next() + 1.0) * (i + 1) as f64) as usize);
    }
    let t = std::time::Instant::now();
    assert_eq!(run(&p, &PolyOptions::new(300)).unwrap_err().code(), "not_ordered");
    println!("{:?}", t.elapsed());
}

/// A fit that nobody wants any more ends.
#[test]
fn cancelled() {
    let xyz = view(&along(&stairs(9, 0.02), 40, 2e-6));
    let pts = PointsView::new(&xyz, None).unwrap();
    for after in [0, 1, 5] {
        let asked = std::sync::atomic::AtomicUsize::new(0);
        let stop = || asked.fetch_add(1, Relaxed) >= after;
        let e = fit_polyline(&pts.asking(&stop), &ls(), &PolyOptions::new(9)).unwrap_err();
        assert_eq!((e, asked.load(Relaxed)), (FitError::Cancelled, after + 1));
    }
    let never = || false;
    assert_eq!(
        fit_polyline(&pts.asking(&never), &ls(), &PolyOptions::new(9)),
        fit_polyline(&pts, &ls(), &PolyOptions::new(9))
    );
}

#[test]
fn card_row_and_bits() {
    polyline_command_row().unwrap().validate().unwrap();
    let fit = PolylineLs { options: PolyOptions::new(3) };
    let card = parse_card(include_str!("../cards/fit.polyline.ls@1.0.0.toml")).unwrap();
    assert!(check(&[fit.algorithm_id()], &[card.id]).is_clean());
    // The same bits on x86-64, ARM64 and wasm32.
    let mut h = Sha256Hasher::new();
    for c in cases().iter().filter(|c| c["expect"] == "ok") {
        h.update(&encode(&poly(c).unwrap().result).unwrap());
    }
    assert_eq!(h.finish(), "sha256:dcc2de1e5907205d485ac777be28f57fb5368d2d1d07f8c393ca8ac300ede836");
}
