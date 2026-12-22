#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! KRN.OUT.RUN acceptance tests of the loop, against `fixtures/out/run-cyl-v1/case.txt`: the excluded set of
//! every iteration by an independent Python model (`fixtures/out/make_ransac_fixtures.py`, with its own
//! cylinder fit). The command is tested in `fid-fit-cmd` and `fid-compose`.

use fid_filter::policy::{OutlierPolicy, PolicyError, PolicySpec, ScaleEstimator, Side};
use fid_filter::run::{reject_outliers, RejectOutcome, RunError, StopCondition, MAX_ITERATIONS};
use fid_fit::contract::{Fit, FitParams, FittedFeature, Method, PointsView, Primitive, Weights};
use fid_fit::ls_cyl::CylinderLs;
use fid_fit::ls_lin::PlaneLs;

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
    reject_outliers(&CylinderLs, &pts, (&FitParams::new(Method::LeastSquares), None), &spec, max, None)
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
    let e = reject_outliers(&PlaneLs, &pts, (&params, None), &spec, 3, None).unwrap_err();
    assert_eq!(e.code(), "invalid_parameter");
    params.weights = Weights::PerPoint(vec![1.0; pts.len()]);
    let e = reject_outliers(&CylinderLs, &pts, (&params, None), &spec, 3, None).unwrap_err();
    assert_eq!(e.code(), "invalid_params");
}

/// A gate runs on the distances that it is given; a second round finds the same points.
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
    let o = reject_outliers(&CylinderLs, &pts, (&params, None), &spec, 9, Some(&far)).unwrap();
    assert_eq!((o.record.excluded(), o.iterations), (&c.spikes[..], 2));
    assert!((radius(&o) - c.clean).abs() < 1e-13);
}
