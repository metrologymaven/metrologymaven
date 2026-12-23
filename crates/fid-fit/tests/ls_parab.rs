//! Acceptance criteria of the spec node KRN.LSQ.CURVE.PARAB that need no command. The expected paraboloids are
//! the least-squares ones of the same rounded points from `fixtures/fit/make_parab_fixtures.py` (60-digit
//! Decimal), with the propagated noise and hand-labelled refusals.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use std::collections::BTreeMap;
use std::f64::consts::TAU;

use fid_fit::contract::{encode, Fit, FitError, FitParams, FittedFeature, Method, PointsView, Weights};
use fid_fit::ls_parab::{fit_paraboloid, paraboloid_command_row, to_fit_result, ParabFit, ParabOptions, ParaboloidLs};
use fid_kci::{check, parse_card};
use fid_solv::mstart::StartSummary;
use fid_testkit::Sha256Hasher;

const CASES: &str = include_str!("../../../fixtures/fit/parab-v1/cases.txt");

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

fn ls() -> FitParams {
    FitParams::new(Method::LeastSquares)
}

fn run(xyz: &[f64], options: &ParabOptions, seed: u64) -> Result<ParabFit, FitError> {
    fit_paraboloid(&PointsView::new(xyz, None).unwrap(), &ls(), options, Some(seed))
}

fn dish(c: &Case, seed: u64) -> Result<ParabFit, FitError> {
    let options = ParabOptions {
        focal: c.get("focal").map(|r| hex(r)[0]),
        // The sign of a given axis does not count.
        axis: c.get("axis").map(|r| hex(r)).map(|d| [-4.0 * d[0], -4.0 * d[1], -4.0 * d[2]]),
        ..Default::default()
    };
    run(&hex(&c["points"]), &options, seed)
}

fn norm(x: V3) -> f64 {
    x.iter().map(|x| x * x).sum::<f64>().sqrt()
}

/// The parts of `w` along and across the unit vector `n`.
fn split(w: V3, n: &[f64]) -> (f64, f64) {
    let along: f64 = w.iter().zip(n).map(|(a, b)| a * b).sum();
    (along, norm(std::array::from_fn(|k| w[k] - along * n[k])))
}

/// AC-1 and AC-3: the least-squares paraboloid of the reference, within three standard deviations of what was
/// planted, for every seed; and no focal length where there is none to be seen.
#[test]
fn ac1_and_ac3_against_the_reference() {
    let (mut good, mut refused) = (0, 0);
    for c in cases() {
        let name = &c["case"];
        for seed in [9, 0, 12345] {
            let got = dish(&c, seed);
            if c["expect"] != "ok" {
                let e = got.unwrap_err();
                assert!(matches!(e, FitError::IllConditionedMeasure { measure: "focal_length", .. }), "{name}: {e}");
                refused += 1;
                continue;
            }
            let m = got.unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(!m.local_optimum_only && !m.weak_axis, "{name}: {:?}", m.per_start);
            let (r, t, s) = (hex(&c["ref"]), hex(&c["truth"]), hex(&c["sigma"]));
            let to = |w: &[f64]| std::array::from_fn(|k| m.vertex[k] - w[k]);
            // The solver stops where the sum of squares no longer falls: a small part of the noise, and more
            // where the noise is what a parameter is lost in.
            let part = |k: usize| 1e-4 * s[k] + 1e-11;
            let (along, across) = split(to(&r), &r[3..6]);
            let turn = split(m.axis, &r[3..6]);
            assert!(turn.0 > 0.0 && turn.1 < part(0), "{name}: axis {:e}", turn.1);
            assert!(across < part(1) && along.abs() < part(2), "{name}: vertex {across:e} {along:e}");
            assert!((m.focal - r[6]).abs() < part(3), "{name}: focal {:e}", m.focal - r[6]);
            assert!((m.result.stats.rms - r[7]).abs() < 1e-12, "{name}: rms");
            let (along, across) = split(to(&t), &t[3..6]);
            assert!(split(m.axis, &t[3..6]).1 <= 3.0 * s[0] + 1e-15, "{name}");
            assert!(across <= 3.0 * s[1] && along.abs() <= 3.0 * s[2], "{name}");
            assert!((m.focal - t[6]).abs() <= 3.0 * s[3], "{name}");
            // The reported uncertainties are those of the reference, for the noise that there is.
            let u = &m.uncertainty;
            let k = u.sigma_m / 1e-5;
            for (got, want) in [(u.axis_rad, s[0]), (u.vertex_m[0], s[1]), (u.vertex_m[1], s[2])] {
                assert!((got / k - want).abs() <= 0.02 * want, "{name}: {got} {want}");
            }
            let focal = u.focal_rel.map_or(0.0, |x| x * m.focal);
            assert!((focal / k - s[3]).abs() <= 0.02 * s[3], "{name}: {focal} {}", s[3]);
            let given = c.get("axis").map(|r| fid_fit::contract::unit_direction(hex(r).try_into().unwrap()).unwrap());
            assert!(given.is_none_or(|d| d == m.axis), "a given one stays: {given:?} {:?}", m.axis);
            assert!(c.get("focal").is_none_or(|r| hex(r)[0] == m.focal), "a given one stays");
            assert!(m.starts.len() == 8 && m.per_start.len() == 8 && m.param_names.len() == m.starts[0].len());
            assert!(matches!(m.per_start[m.best_index as usize], StartSummary::Converged { .. }));
            good += 1;
        }
    }
    assert_eq!((good, refused), (33, 9));
}

/// REQ-002: the residual is the distance from the surface: against a scan of the meridian with golden sections.
#[test]
fn residuals_are_distances() {
    for c in cases().iter().filter(|c| c["expect"] == "ok") {
        let m = dish(c, 9).unwrap();
        for (q, e) in hex(&c["points"]).chunks_exact(3).zip(&m.result.residuals) {
            let (z, rho) = split(std::array::from_fn(|k| q[k] - m.vertex[k]), &m.axis);
            let far = |t: f64| (rho - t).hypot(z - t * t / (4.0 * m.focal));
            let (mut a, mut b) = (0.0, 2.0 * rho + 1e-3);
            for _ in 0..200 {
                let (l, h) = (a + (b - a) / 3.0, b - (b - a) / 3.0);
                if far(l) < far(h) {
                    b = h;
                } else {
                    a = l;
                }
            }
            let want = if z < rho * rho / (4.0 * m.focal) { far(a) } else { -far(a) };
            // Coordinates of 100 m leave some 1e-14 m of their own.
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

/// Points of a dish about z with vertex 0: radii from `from` to `to`, a part of the turn, turned by `tilt` about x.
fn points(
    n: usize,
    focal: f64,
    (from, to): (f64, f64),
    turn: f64,
    tilt: f64,
    noise: f64,
    u: &mut impl FnMut() -> f64,
) -> Vec<f64> {
    let (s, c) = tilt.sin_cos();
    (0..n)
        .flat_map(|_| {
            let (a, r) = (TAU * turn * u(), (from * from + (to * to - from * from) * u()).sqrt());
            let z = r * r / (4.0 * focal) + noise * (2.0 * u() - 1.0);
            let y = r * a.sin();
            [r * a.cos(), c * y - s * z, s * y + c * z]
        })
        .collect()
}

/// Sectors, rings and parts beside the vertex, in every direction: found, or said to be in doubt.
#[test]
fn parts_of_dishes() {
    let mut u = random(77);
    let (mut good, mut marked) = (0, 0);
    for k in 0..60 {
        let focal = 0.1 * 30f64.powf(u());
        let far = focal * (0.4 + 1.2 * u());
        let from = if k % 3 == 1 { 0.5 * far } else { 0.0 };
        let turn = if k % 3 == 2 { 0.3 } else { 1.0 };
        let p = points(200, focal, (from, far), turn, 3.1 * u(), 1e-5, &mut u);
        match run(&p, &ParabOptions::default(), k) {
            Ok(m) if !m.local_optimum_only && !m.weak_axis => {
                let s = m.uncertainty.focal_rel.unwrap() * focal;
                assert!((m.focal - focal).abs() < 5.0 * s, "{k}: {} {focal} {s}", m.focal);
                assert!(m.result.stats.rms < 7e-6 && norm(m.vertex) < 5.0 * m.uncertainty.vertex_m[0] + 1e-5, "{k}");
                good += 1;
            }
            Ok(_) => marked += 1,
            Err(e) => panic!("{k}: {e}"),
        }
    }
    assert!(good >= 57, "{good} {marked}");
}

/// Turned as a whole by the unit quaternion along four numbers, and the direction of the z axis then.
fn turned(p: &[f64], q: [f64; 4]) -> (Vec<f64>, V3) {
    let n = q.iter().map(|x| x * x).sum::<f64>().sqrt();
    let [w, x, y, z] = q.map(|x| x / n);
    let m = [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w)],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w)],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y)],
    ];
    let to = |p: &[f64]| m.map(|r| (r[0] * p[0] + r[1] * p[1]) + r[2] * p[2]);
    (p.chunks_exact(3).flat_map(to).collect(), to(&[0.0, 0.0, 1.0]))
}

/// Parts far beside the vertex, where the best bowl over the plane of the points is another dish. In every direction the
/// planted dish is found, or a mark says that it may not be: never another one without a mark.
#[test]
fn patches_far_from_the_vertex() {
    let mut u = random(4711);
    let noise = 2e-5;
    let (mut good, mut all) = (0, 0);
    for (centre, radius) in [(0.5, 0.2), (1.0, 0.5), (2.0, 0.5), (3.0, 1.0), (4.2, 0.5), (4.2, 1.0), (4.2, 1.5)] {
        for k in 0..6 {
            let p: Vec<f64> = (0..200)
                .flat_map(|_| {
                    let (a, r) = (TAU * u(), radius * u().sqrt());
                    let (x, y) = (centre + r * a.cos(), r * a.sin());
                    let (z, e) = ((x * x + y * y) / 4.0, noise * (2.0 * u() - 1.0));
                    // Off the surface along its normal.
                    let l = (1.0 + (x * x + y * y) / 4.0).sqrt();
                    [x - e * x / (2.0 * l), y - e * y / (2.0 * l), z + e / l]
                })
                .collect();
            let (p, d) = turned(&p, std::array::from_fn(|_| 2.0 * u() - 1.0));
            let m = run(&p, &ParabOptions::default(), k).unwrap_or_else(|e| panic!("{centre} {radius} {k}: {e}"));
            all += 1;
            if m.local_optimum_only || m.weak_axis {
                continue;
            }
            let (along, across) = split(m.axis, &d);
            assert!(along > 0.0 && across < 5.0 * m.uncertainty.axis_rad, "{centre} {radius} {k}: {across}");
            assert!(m.result.stats.rms < 0.7 * noise, "{centre} {radius} {k}: {}", m.result.stats.rms);
            assert!((m.focal - 1.0).abs() < 5.0 * m.uncertainty.focal_rel.unwrap(), "{centre} {radius} {k}");
            good += 1;
        }
    }
    assert!(good >= all - 2, "{good} of {all}");
}

/// Dishes with focal lengths of up to 15 diameters: with a free and a given axis and focal length.
#[test]
fn shallow_dishes() {
    let mut u = random(99);
    for k in [1.0, 2.5, 5.0, 8.0, 15.0] {
        for noise in [1e-7, 1e-6] {
            let p = points(400, k, (0.0, 0.5), 1.0, 0.0, noise, &mut u);
            let (p, d) = turned(&p, std::array::from_fn(|_| 2.0 * u() - 1.0));
            for (focal, axis) in [(None, None), (None, Some(d)), (Some(k), None)] {
                let options = ParabOptions { focal, axis, ..Default::default() };
                let m = run(&p, &options, 1).unwrap_or_else(|e| panic!("{k} {noise} {focal:?} {axis:?}: {e}"));
                assert!(!m.local_optimum_only && m.result.stats.rms < 0.7 * noise, "{k} {noise}");
                assert!(m.weak_axis == (m.uncertainty.axis_rad > 5e-3));
                assert!((m.focal / k - 1.0).abs() <= 5.0 * m.uncertainty.focal_rel.unwrap_or(0.0), "{k} {noise}");
                assert!(split(m.axis, &d).1 <= 5.0 * m.uncertainty.axis_rad + 1e-15, "{k} {noise}");
            }
        }
    }
}

/// Channels that take turns, as many as there are points in the stride of an even choice: all of them are seen.
#[test]
fn scan_lines_that_take_turns() {
    let mut u = random(8);
    for (n, channels) in [(4096, 32), (40_960, 10), (65_536, 16)] {
        let p: Vec<f64> = (0..n)
            .flat_map(|i| {
                let y = (f64::from(i % channels) + 0.5) / f64::from(channels) - 0.5;
                let x = f64::from(i) / f64::from(n) - 0.5;
                [x, y, (x * x + y * y) / 2.0 + 1e-5 * (2.0 * u() - 1.0)]
            })
            .collect();
        let m = run(&p, &ParabOptions::default(), 1).unwrap();
        assert!(!m.local_optimum_only && !m.weak_axis && (m.focal - 0.5).abs() < 1e-5, "{channels}: {}", m.focal);
        assert!(m.result.stats.rms < 6.5e-6, "{channels}: {}", m.result.stats.rms);
    }
}

/// More points than the starts take: the result is that of all of them, which the gradient shows.
#[test]
fn many_points_are_all_fitted() {
    let mut u = random(5);
    let p = points(10_000, 0.5, (0.0, 0.5), 1.0, 0.3, 1e-5, &mut u);
    let m = run(&p, &ParabOptions::default(), 1).unwrap();
    assert_eq!(m.result.residuals.len(), 10_000);
    // About the solution the sum of squares falls in no direction: a step of a tenth of the noise costs.
    let cost = |options: &ParabOptions| run(&p, options, 1).unwrap().result.stats.rms;
    let step = 0.1 * m.uncertainty.focal_rel.unwrap() * m.focal;
    let least = m.result.stats.rms;
    let near = [-step, step].map(|s| cost(&ParabOptions { focal: Some(m.focal + s), ..Default::default() }));
    assert!(near.iter().all(|c| *c > least), "{least} {near:?}");
    // By symmetry of the parabola of costs the least one is at the fitted focal length.
    assert!((near[0] - near[1]).abs() < 0.02 * (near[0] + near[1] - 2.0 * least), "{least} {near:?}");
}

#[test]
fn refusals() {
    let mut u = random(32);
    let p = points(200, 0.3, (0.0, 0.3), 1.0, 0.4, 1e-6, &mut u);
    let pts = PointsView::new(&p, None).unwrap();
    let mut weights = ls();
    weights.weights = Weights::PerPoint(vec![1.0; 200]);
    for params in [&FitParams::new(Method::MinimumZone), &weights] {
        let e = fit_paraboloid(&pts, params, &ParabOptions::default(), None).unwrap_err();
        assert_eq!(e.code(), "invalid_params");
    }
    let none = ParabOptions::default();
    for (options, field) in [
        (ParabOptions { focal: Some(0.0), ..none }, "paraboloid.focal"),
        (ParabOptions { focal: Some(f64::NAN), ..none }, "paraboloid.focal"),
        (ParabOptions { axis: Some([0.0; 3]), ..none }, "paraboloid.axis"),
        (ParabOptions { focal_cond_limit: 0.0, ..none }, "paraboloid.focal_cond_limit"),
        (ParabOptions { max_axis_u_rad: f64::NAN, ..none }, "paraboloid.max_axis_u_rad"),
    ] {
        assert_eq!(run(&p, &options, 0).unwrap_err(), FitError::InvalidParams { field });
    }
    assert_eq!(run(&p[..15], &none, 0).unwrap_err().code(), "too_few_points");
    // The limit is that of the call.
    let rel = run(&p, &none, 0).unwrap().uncertainty.focal_rel.unwrap();
    assert!(run(&p, &ParabOptions { focal_cond_limit: rel * 1.001, ..none }, 0).is_ok());
    let e = run(&p, &ParabOptions { focal_cond_limit: rel * 0.999, ..none }, 0).unwrap_err();
    assert!(matches!(e, FitError::IllConditionedMeasure { measure: "focal_length", value } if value == rel));
    // A plane with noise, a sphere's cap with a given focal length that is far off, and points without shape.
    let flat: Vec<f64> = (0..200).flat_map(|_| [u(), u(), 1e-5 * u()]).collect();
    assert!(ParaboloidLs.fit(&PointsView::new(&flat, None).unwrap(), &ls(), None).is_err());
    let e = run(&flat, &ParabOptions { focal: Some(0.3), ..none }, 0);
    assert!(e.is_err(), "{e:?}");
    for k in 0..6 {
        let blob: Vec<f64> = (0..150).flat_map(|_| [u(), u(), u()]).collect();
        let e = ParaboloidLs.fit(&PointsView::new(&blob, None).unwrap(), &ls(), None);
        assert!(e.is_err(), "{k}: {:?}", e.map(|r| (r.feature, r.stats)));
    }
}

#[test]
fn card_row_and_bits() {
    paraboloid_command_row().unwrap().validate().unwrap();
    let card = parse_card(include_str!("../cards/fit.paraboloid.ls@1.0.0.toml")).unwrap();
    assert!(check(&[ParaboloidLs.algorithm_id()], &[card.id]).is_clean());
    // The same bits on x86-64, ARM64 and wasm32.
    let mut h = Sha256Hasher::new();
    for c in cases().iter().filter(|c| c["expect"] == "ok") {
        let r = to_fit_result(dish(c, 9).unwrap()).unwrap();
        assert!(matches!(r.feature, FittedFeature::Paraboloid { .. }));
        h.update(&encode(&r).unwrap());
    }
    assert_eq!(h.finish(), "sha256:0645df5c5f8b921c8fe46c74f48f1a7e4ef932ca54796d9db7d4b06f1c7d19c9");
}

/// `cargo test --release -p fid-fit --test ls_parab -- --ignored --nocapture`
#[test]
#[ignore]
fn time() {
    let mut u = random(33);
    for n in [1_000, 100_000, 1_000_000] {
        let p = points(n, 0.5, (0.0, 0.5), 1.0, 0.3, 1e-5, &mut u);
        let t = std::time::Instant::now();
        let m = run(&p, &ParabOptions::default(), 1).unwrap();
        eprintln!("{n}: {:?}, {:?}", t.elapsed(), m.uncertainty);
    }
}
