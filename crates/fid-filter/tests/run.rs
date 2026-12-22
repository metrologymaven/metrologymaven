#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! KRN.OUT.RUN acceptance tests of the loop, against `fixtures/out/run-cyl-v1/case.txt`: the excluded set of
//! every iteration by an independent Python model (`fixtures/out/make_ransac_fixtures.py`, with its own
//! cylinder fit). The command is tested in `fid-fit-cmd` and `fid-compose`.

use fid_filter::policy::{OutlierPolicy, PolicyError, PolicySpec, ScaleEstimator, Side};
use fid_filter::run::{reject_outliers, RejectOutcome, RunError, StopCondition, MAX_ITERATIONS};
use fid_fit::contract::{Fit, FitParams, FittedFeature, Method, PointsView, Primitive, Weights};
use fid_fit::ls_cyl::CylinderLs;
use fid_fit::ls_lin::PlaneLs;
use fid_fit::ls_rnd::{default_params, SphereLs};
use fid_fit::mz_sph::SphereMz;
use std::cell::Cell;

const CASE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/out/run-cyl-v1/case.txt");

#[derive(Default)]
struct Case {
    k: f64,
    xyz: Vec<f64>,
    spikes: Vec<u32>,
    clean: f64,
    last: f64,
    rounds: Vec<Vec<u32>>,
}

fn case() -> Case {
    let hex = |v: &str| f64::from_bits(u64::from_str_radix(v, 16).unwrap());
    let mut c = Case::default();
    for line in std::fs::read_to_string(CASE).unwrap().lines().filter(|l| !l.starts_with('#')) {
        let (key, rest) = line.split_once(' ').unwrap();
        let ints = || rest.split(' ').map(|x| x.parse().unwrap()).collect::<Vec<u32>>();
        match key {
            "k" => c.k = hex(rest),
            "p" => c.xyz.extend(rest.split(' ').map(hex)),
            "spikes" => c.spikes = ints(),
            "clean" => c.clean = hex(rest),
            "final" => c.last = hex(rest),
            "round" => c.rounds.push(ints()),
            other => panic!("{other}"),
        }
    }
    c
}

fn robust(k: f64) -> OutlierPolicy {
    OutlierPolicy::RobustScale { k, scale: ScaleEstimator::Mad, side: Side::Both }
}

fn run(c: &Case, policy: OutlierPolicy, share: f64, max: u32) -> Result<RejectOutcome, RunError> {
    let spec = PolicySpec { policy, max_excluded_fraction: share, target: Primitive::Cylinder };
    let pts = PointsView::new(&c.xyz, None).unwrap();
    reject_outliers(&CylinderLs, &pts, (&FitParams::new(Method::LeastSquares), None), (&spec, max), None, &|| false)
}

fn radius(o: &RejectOutcome) -> f64 {
    let FittedFeature::Cylinder { r, .. } = o.fit.feature else { panic!() };
    r
}

/// AC-1, and AC-3 at every length. Point 84 is left out in the second iteration and comes back in the
/// third (REQ-002).
#[test]
fn every_iteration_is_that_of_the_model() {
    let c = case();
    for max in 1..c.rounds.len() as u32 {
        let o = run(&c, robust(c.k), 0.25, max).unwrap();
        assert_eq!((o.iterations, o.stop), (max, StopCondition::IterationLimit));
        assert_eq!(o.record.excluded(), c.rounds[max as usize - 1]);
        assert_eq!(o.fit.residuals.len(), c.xyz.len() / 3 - o.record.excluded_count());
    }
    assert!(c.rounds[1].contains(&84) && !c.rounds[2].contains(&84));

    let o = run(&c, robust(c.k), 0.25, 10).unwrap();
    assert_eq!((o.iterations as usize, o.stop), (c.rounds.len(), StopCondition::FixedPoint));
    assert_eq!(o.record.excluded(), c.rounds[c.rounds.len() - 1]);
    assert!(c.spikes.iter().all(|i| o.record.excluded().contains(i)));
    assert!((radius(&o) - c.clean).abs() < 1e-7);
    assert!((radius(&o) - c.last).abs() < 1e-13);

    // REQ-003: the impact is from the fit of all points to the last one.
    let pts = PointsView::new(&c.xyz, None).unwrap();
    let all = CylinderLs.fit(&pts, &FitParams::new(Method::LeastSquares), None).unwrap();
    let impact = o.record.impact().unwrap();
    assert_eq!(impact.before(), &(all.feature, all.stats));
    assert_eq!(impact.after(), &(o.fit.feature.clone(), o.fit.stats));
}

#[test]
fn clean_points_stay_and_nothing_is_disclosed() {
    let mut c = case();
    let kept = |i: usize| !c.rounds[c.rounds.len() - 1].contains(&(i as u32 / 3));
    c.xyz = c.xyz.iter().enumerate().filter(|(i, _)| kept(*i)).map(|(_, x)| *x).collect();
    let o = run(&c, robust(20.0), 0.25, 5).unwrap();
    assert_eq!((o.iterations, o.stop), (1, StopCondition::FixedPoint));
    assert_eq!((o.record.excluded_count(), o.record.impact()), (0, None));
    assert!((radius(&o) - c.clean).abs() < 1e-13);
}

/// AC-4 and the refusals before a fit.
#[test]
fn guards_and_parameters() {
    let c = case();
    let e = run(&c, robust(0.5), 0.25, 10).unwrap_err();
    assert!(matches!(e, RunError::Policy(PolicyError::ExcessiveExclusion { .. })), "{e:?}");
    assert_eq!(e.code(), "excessive_exclusion");
    for max in [0, MAX_ITERATIONS + 1] {
        assert_eq!(run(&c, robust(3.0), 0.25, max).unwrap_err().code(), "invalid_parameter");
    }
    let gate = OutlierPolicy::NominalGate { max_distance_m: 1e-3 };
    assert_eq!(run(&c, gate, 0.25, 3).unwrap_err().code(), "nominal_distances");
    let ransac = OutlierPolicy::Ransac { threshold_m: 1e-3, iterations: 5, min_inliers: 10, seed: 1 };
    assert_eq!(run(&c, ransac, 0.25, 3).unwrap_err().code(), "invalid_parameter");

    let pts = PointsView::new(&c.xyz, None).unwrap();
    let spec = PolicySpec { policy: robust(3.0), max_excluded_fraction: 0.25, target: Primitive::Cylinder };
    let mut params = FitParams::new(Method::LeastSquares);
    let e = reject_outliers(&PlaneLs, &pts, (&params, None), (&spec, 3), None, &|| false).unwrap_err();
    assert_eq!(e.code(), "invalid_parameter");
    params.weights = Weights::PerPoint(vec![1.0; pts.len()]);
    let e = reject_outliers(&CylinderLs, &pts, (&params, None), (&spec, 3), None, &|| false).unwrap_err();
    assert_eq!(e.code(), "invalid_params");
}

/// A gate runs on the distances that it is given.
#[test]
fn a_gate_takes_the_nominal_distances() {
    let c = case();
    let pts = PointsView::new(&c.xyz, None).unwrap();
    let mut far = vec![0.0; pts.len()];
    for i in &c.spikes {
        far[*i as usize] = -1e-3;
    }
    let policy = OutlierPolicy::ToleranceBand { lower_m: -1e-4, upper_m: 1e-4 };
    let spec = PolicySpec { policy, max_excluded_fraction: 0.25, target: Primitive::Cylinder };
    let params = FitParams::new(Method::LeastSquares);
    let o = reject_outliers(&CylinderLs, &pts, (&params, None), (&spec, 9), Some(&far), &|| false).unwrap();
    // It judges the points and not a fit, so once is enough.
    assert_eq!((o.record.excluded(), o.iterations), (&c.spikes[..], 1));
    assert!((radius(&o) - c.clean).abs() < 1e-13);
}

fn random(mut s: u64) -> impl FnMut() -> f64 {
    move || {
        s = s.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (s >> 11) as f64 / 2f64.powi(53)
    }
}

/// `n` points of a ball of 12.5 mm down to the height `low`, 2 um of noise; those of `bad` are elsewhere.
fn ball(n: usize, low: f64, seed: u64, bad: impl Fn(usize, &mut dyn FnMut() -> f64) -> Option<[f64; 3]>) -> Vec<f64> {
    let mut u = random(seed);
    let mut q = Vec::new();
    for i in 0..n {
        let (z, a) = (low + (1.0 - low) * u(), std::f64::consts::TAU * u());
        let (w, r) = ((1.0 - z * z).sqrt(), 0.0125 + 2e-6 * (u() - 0.5));
        let good = [r * w * a.cos(), r * w * a.sin(), r * z];
        q.extend(bad(i, &mut u).unwrap_or(good));
    }
    q
}

/// The fit of all points is refused, as coplanar or seen from one side, only because of the points that have
/// to go: a policy on the points does not need it, one on residuals gets a lenient one, and the record says so.
#[test]
fn contaminated_balls() {
    let params = default_params();
    let mut refused = 0;
    for seed in 1..=12u64 {
        for low in [-1.0, 0.0] {
            // A fifth to two fifths of the points anywhere in the box.
            let part = 0.2 + 0.1 * (seed % 3) as f64;
            let q =
                ball(200, low, seed, |i, u| (i as f64 <= 200.0 * part).then(|| [0, 1, 2].map(|_| 0.03 * (u() - 0.5))));
            let policy = OutlierPolicy::Ransac { threshold_m: 1e-5, iterations: 500, min_inliers: 60, seed };
            let spec = PolicySpec { policy, max_excluded_fraction: 0.5, target: Primitive::Sphere };
            let pts = PointsView::new(&q, None).unwrap();
            for fit in [&SphereLs as &dyn Fit, &SphereMz] {
                let mut params = params.clone();
                params.method = if fit.algorithm_id().method == "mz" { Method::MinimumZone } else { params.method };
                let o = reject_outliers(fit, &pts, (&params, Some(1)), (&spec, 5), None, &|| false)
                    .unwrap_or_else(|e| panic!("{seed} {low} {}: {e}", fit.algorithm_id()));
                let FittedFeature::Sphere { c, r } = o.fit.feature else { panic!() };
                // A stray point within the threshold stays, and it moves the narrowest zone of half a ball
                // more than the least-squares ball.
                let tol = if params.method == Method::MinimumZone { 5e-5 } else { 1e-5 };
                assert!((r - 0.0125).abs() < tol && c.iter().all(|x| x.abs() < tol), "{seed} {low}: {r}");
                assert_eq!(o.stop, StopCondition::FixedPoint);
                match (o.record.impact(), o.record.refused_before()) {
                    (Some(_), None) => {}
                    (None, Some((code, after))) => {
                        refused += 1;
                        assert!(["coplanar", "insufficient_coverage", "flagged_fit"].contains(&code), "{code}");
                        assert_eq!(after, &(o.fit.feature.clone(), o.fit.stats));
                        let text = String::from_utf8(o.record.encode().unwrap()).unwrap();
                        assert!(text.contains(&format!("{{\"before\":null,\"refused\":\"{code}\"")), "{text}");
                    }
                    other => panic!("{other:?}"),
                }
            }
            // One spike of 2 to 5 mm.
            let q =
                ball(100, low, seed, |i, _| (i == 7).then_some([0.0, 0.003, 0.0125 + 0.001 * (2 + seed % 4) as f64]));
            let spec = PolicySpec { policy: robust(6.0), max_excluded_fraction: 0.25, target: Primitive::Sphere };
            let pts = PointsView::new(&q, None).unwrap();
            let o = reject_outliers(&SphereLs, &pts, (&params, None), (&spec, 20), None, &|| false)
                .unwrap_or_else(|e| panic!("spike {seed} {low}: {e}"));
            let FittedFeature::Sphere { r, .. } = o.fit.feature else { panic!() };
            assert!((r - 0.0125).abs() < 1e-5 && o.record.excluded().contains(&7), "spike {seed} {low}: {r}");
        }
    }
    assert!(refused > 10, "{refused}");
}

/// The final fit has the thresholds of the call: what is flat after the outliers went is refused.
#[test]
fn the_final_fit_is_as_strict_as_the_call() {
    let mut u = random(3);
    let q: Vec<f64> = (0..60).flat_map(|_| [0.02 * u(), 0.02 * u(), 1e-5 * u()]).collect();
    let spec = PolicySpec { policy: robust(3.0), max_excluded_fraction: 0.25, target: Primitive::Sphere };
    let pts = PointsView::new(&q, None).unwrap();
    assert!(reject_outliers(&SphereLs, &pts, (&default_params(), None), (&spec, 20), None, &|| false).is_err());
}

/// Exact points have residuals of some rounding errors, among which nothing is an outlier; one spike still is.
#[test]
fn rounding_is_no_outlier() {
    let mut u = random(5);
    let mut q: Vec<f64> = (0..144)
        .flat_map(|_| {
            let (z, a) = (2.0 * u() - 1.0, std::f64::consts::TAU * u());
            let w = (1.0 - z * z).sqrt();
            [0.0125 * w * a.cos() + 0.3, 0.0125 * w * a.sin(), 0.0125 * z]
        })
        .collect();
    for (k, want) in [(2.0, vec![]), (3.0, vec![]), (3.0, vec![9u32])] {
        if !want.is_empty() {
            q[29] += 1e-4;
        }
        let spec = PolicySpec { policy: robust(k), max_excluded_fraction: 0.5, target: Primitive::Sphere };
        let pts = PointsView::new(&q, None).unwrap();
        let o = reject_outliers(&SphereLs, &pts, (&default_params(), None), (&spec, 50), None, &|| false).unwrap();
        assert_eq!((o.record.excluded(), o.stop), (&want[..], StopCondition::FixedPoint), "{k}");
    }
}

/// A run that goes round says so, whatever the limit, and gives the same result for every limit.
#[test]
fn a_cycle_is_named() {
    let params = FitParams::new(Method::LeastSquares);
    let spec = PolicySpec { policy: robust(2.0), max_excluded_fraction: 0.6, target: Primitive::Plane };
    let mut cycles = 0;
    for seed in 1..=400 {
        let mut u = random(seed);
        let q: Vec<f64> = (0..12).flat_map(|_| [u(), u(), 1e-3 * (u() + u() + u() - 1.5)]).collect();
        let pts = PointsView::new(&q, None).unwrap();
        let run = |max| reject_outliers(&PlaneLs, &pts, (&params, None), (&spec, max), None, &|| false);
        let Ok(o) = run(100) else { continue };
        assert_ne!(o.stop, StopCondition::IterationLimit, "{seed}");
        assert_eq!(o.fit.residuals.len(), 12 - o.record.excluded_count());
        if o.stop == StopCondition::Cycle {
            cycles += 1;
            assert_eq!(run(1000).unwrap(), o);
        }
    }
    assert!(cycles > 5, "{cycles}");
}

#[test]
fn a_run_can_be_cancelled_and_is_bounded() {
    let q = ball(100, -1.0, 1, |_, _| None);
    let pts = PointsView::new(&q, None).unwrap();
    let spec = |iterations| PolicySpec {
        policy: OutlierPolicy::Ransac { threshold_m: 1e-5, iterations, min_inliers: 60, seed: 1 },
        max_excluded_fraction: 0.5,
        target: Primitive::Sphere,
    };
    let asked = Cell::new(0);
    let cancelled = || {
        asked.set(asked.get() + 1);
        asked.get() > 20
    };
    let params = default_params();
    let e = reject_outliers(&SphereLs, &pts, (&params, None), (&spec(500), 5), None, &cancelled).unwrap_err();
    assert_eq!((e, asked.get()), (RunError::Cancelled, 21));
    let many = ball(20_000, -1.0, 1, |_, _| None);
    let many = PointsView::new(&many, None).unwrap();
    let e = reject_outliers(&SphereLs, &many, (&params, None), (&spec(1_000_000), 5), None, &|| false).unwrap_err();
    assert!(e.to_string().contains("too_much_work"), "{e}");
}
