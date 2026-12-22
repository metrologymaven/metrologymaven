#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! KRN.OUT.RANSAC acceptance tests AC-1..AC-4, against `fixtures/out/ransac-contam-v1/cases.txt`: the sets
//! that an independent Python model (`fixtures/out/make_ransac_fixtures.py`: its own random numbers,
//! samples and solutions) keeps, so AC-2 holds on each target on which this test passes.

use fid_filter::policy::{apply, OutlierPolicy, PolicyError, PolicyMethod, PolicySpec};
use fid_filter::ransac::{Ransac, TARGETS};
use fid_fit::contract::{Constraint, FitParams, FittedFeature, Method, PointsView, Primitive};

const CASES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/out/ransac-contam-v1/cases.txt");

struct Case {
    primitive: Primitive,
    threshold_m: f64,
    iterations: u32,
    xyz: Vec<f64>,
    planted: Vec<u32>,
    kept: Vec<(u64, Vec<u32>)>,
}

fn hex(v: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(v, 16).unwrap())
}

fn indices(v: &[&str]) -> Vec<u32> {
    v.iter().map(|x| x.parse().unwrap()).collect()
}

fn cases() -> Vec<Case> {
    let mut out: Vec<Case> = Vec::new();
    for line in std::fs::read_to_string(CASES).unwrap().lines().filter(|l| !l.starts_with('#')) {
        let w: Vec<&str> = line.split(' ').collect();
        if w[0] == "case" {
            out.push(Case {
                primitive: Primitive::parse(w[1]).unwrap(),
                threshold_m: hex(w[2]),
                iterations: w[3].parse().unwrap(),
                xyz: vec![],
                planted: vec![],
                kept: vec![],
            });
            continue;
        }
        let c = out.last_mut().unwrap();
        match w[0] {
            "p" => c.xyz.extend(w[1..].iter().map(|x| hex(x))),
            "planted" => c.planted = indices(&w[1..]),
            "kept" => c.kept.push((w[1].parse().unwrap(), indices(&w[3..]))),
            other => panic!("{other}"),
        }
    }
    assert_eq!(out.len(), 5);
    out
}

fn params() -> FitParams {
    let mut p = FitParams::new(Method::LeastSquares);
    p.constraints.push(Constraint::ProjectionPlane { p: [0.0; 3], n: [0.0, 0.0, 1.0] });
    p
}

/// Neither the feature nor the residuals are read.
const ANY: FittedFeature = FittedFeature::Point { c: [0.0; 3] };

fn policy(threshold_m: f64, iterations: u32, min_inliers: u32, seed: u64) -> OutlierPolicy {
    OutlierPolicy::Ransac { threshold_m, iterations, min_inliers, seed }
}

fn excluded(p: OutlierPolicy, target: Primitive, xyz: &[f64]) -> Result<Vec<u32>, PolicyError> {
    let pts = PointsView::new(xyz, None).unwrap();
    let spec = PolicySpec { policy: p, max_excluded_fraction: 0.6, target };
    let method = Ransac::new(p, target, &params())?;
    apply(&spec, &method, &pts, &ANY, &vec![0.0; pts.len()], None).map(|r| r.exclusion().excluded().to_vec())
}

/// AC-1, AC-2 and AC-3.
#[test]
fn the_model_keeps_the_same_points() {
    for c in cases() {
        for (seed, kept) in &c.kept {
            let p = policy(c.threshold_m, c.iterations, 100, *seed);
            let out = excluded(p, c.primitive, &c.xyz).unwrap();
            let expected: Vec<u32> = (0..c.xyz.len() as u32 / 3).filter(|i| !kept.contains(i)).collect();
            assert_eq!(out, expected, "{:?} seed {seed}", c.primitive);
            assert_eq!(excluded(p, c.primitive, &c.xyz).unwrap(), out);

            let lost = c.planted.iter().filter(|i| out.contains(i)).count();
            let others = c.xyz.len() / 3 - c.planted.len();
            let caught = out.len() - lost;
            assert!(lost * 100 <= c.planted.len() && caught * 100 >= others * 99, "{:?}", c.primitive);
        }
    }
}

/// The spec of a round: more rounds never give a smaller consensus, and the first rounds are the same.
#[test]
fn rounds_do_not_depend_on_their_number() {
    for c in cases() {
        let pts = PointsView::new(&c.xyz, None).unwrap();
        let mut last = 0;
        for iterations in [100, 200, 400] {
            let r = Ransac::new(policy(c.threshold_m, iterations, 1, 7), c.primitive, &params()).unwrap();
            let kept = r.consensus(&pts).unwrap();
            assert!(kept.len() >= last);
            last = kept.len();
        }
    }
}

/// AC-4: no plane through points of a line, no sphere through those of a plane, nothing through one place.
#[test]
fn degenerate_samples_give_no_consensus() {
    let line: Vec<f64> = (0..100).flat_map(|i| [0.001 * f64::from(i), 0.002 * f64::from(i), 0.5]).collect();
    let p = policy(1e-3, 50, 4, 7);
    for t in [Primitive::Plane, Primitive::Circle2, Primitive::Circle3, Primitive::Sphere] {
        assert_eq!(excluded(p, t, &line), Err(PolicyError::NoConsensus), "{t:?}");
    }
    assert_eq!(excluded(p, Primitive::Line3, &line), Ok(vec![]));
    let flat: Vec<f64> = (0..100).flat_map(|i| [0.001 * f64::from(i % 10), 0.001 * f64::from(i / 10), 0.5]).collect();
    assert_eq!(excluded(p, Primitive::Sphere, &flat), Err(PolicyError::NoConsensus));
    let place = [0.25; 30];
    for t in TARGETS {
        assert_eq!(excluded(p, t, &place), Err(PolicyError::NoConsensus), "{t:?}");
    }
}

#[test]
fn too_small_a_consensus_and_wrong_parameters_are_refused() {
    let c = &cases()[0];
    let need = policy(c.threshold_m, 100, 299, 7);
    assert_eq!(excluded(need, c.primitive, &c.xyz), Err(PolicyError::NoConsensus));
    assert_eq!(PolicyError::NoConsensus.code(), "no_consensus");

    // The guards of the policy model hold here too.
    let p = policy(c.threshold_m, 500, 100, 7);
    let pts = PointsView::new(&c.xyz, None).unwrap();
    let spec = PolicySpec { policy: p, max_excluded_fraction: 0.25, target: c.primitive };
    let r = Ransac::new(p, c.primitive, &params()).unwrap();
    let e = apply(&spec, &r, &pts, &ANY, &vec![0.0; pts.len()], None).unwrap_err();
    assert_eq!(e.code(), "excessive_exclusion");
    let e = r.exclude(&pts, &ANY, &[], Some(&[])).unwrap_err();
    assert_eq!(e, PolicyError::NominalDistances { required: false });

    for (p, target, code) in [
        (policy(0.0, 1, 3, 0), Primitive::Plane, "threshold_m"),
        (policy(1e-3, 0, 3, 0), Primitive::Plane, "iterations"),
        (policy(1e-3, 1, 3, 0), Primitive::Cylinder, "target"),
        (OutlierPolicy::NominalGate { max_distance_m: 1.0 }, Primitive::Plane, "policy"),
    ] {
        match Ransac::new(p, target, &params()) {
            Err(PolicyError::InvalidParameter { field, .. }) => assert_eq!(field, code),
            other => panic!("{other:?}"),
        }
    }
}
