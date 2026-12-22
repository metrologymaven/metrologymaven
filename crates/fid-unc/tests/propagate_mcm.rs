//! `UNC.PROP.MCM.CMD` on a project in memory: the threads, the end of a run, trials without a value and a call
//! that is cancelled. The models are made of the operators of `fid-kunc`; `crates/fid-compose` runs the command
//! over the bus.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_canon::CValue;
use fid_kunc::prop::mcm::block::{run_block, BlockModel, BlockSpec, SamplingPlan};
use fid_kunc::prop::mcm::samples;
use fid_unc::propagate::{PropagateError, PROPAGATE_LPU, PROPAGATE_MCM};
use std::cell::Cell;

/// `u_c` of `y = a + b` with u = 0.3 um and 0.4 um.
const U: f64 = 5e-7;
/// The value of the result, in m.
const V: f64 = 0.010004;

fn sum() -> World {
    World::new(budget(&[("a", "length", normal(0.0, 3e-7, M)), ("b", "length", normal(0.0, 4e-7, M))]), &["a"])
}

fn mcm(w: &World, seed: u32, more: &[(&str, f64)]) -> Result<CValue, PropagateError> {
    let mut params = vec![("result", CValue::Str("R-1".into())), ("seed", CValue::Num(f64::from(seed)))];
    params.extend(more.iter().map(|(k, v)| (*k, CValue::Num(*v))));
    w.call(PROPAGATE_MCM, &params)
}

/// AC-2: the interval of a normal distribution is `y -+ 1.959964 u`. The run says how close it has to be.
#[test]
fn a_sum_of_normal_inputs_has_the_known_interval() {
    let got = mcm(&sum(), 7, &[]).unwrap();
    assert_eq!((get(&got, "converged"), text(&got, "failed_trials").as_str()), (&CValue::Bool(true), "0"));
    assert_eq!((number(&got, "y"), number(&got, "value")), (V, V));
    let tolerance = number(&got, "tolerance");
    assert_eq!(tolerance, 5e-9, "half of the second digit of 0.50 um");
    let (u, ends) = (number(&got, "u"), numbers(&got, "interval"));
    assert!((u - U).abs() < tolerance, "{u}");
    let k = 1.959_963_984_540_054;
    assert!((ends[0] - (V - k * U)).abs() < tolerance && (ends[1] - (V + k * U)).abs() < tolerance, "{ends:?}");
    let shortest = numbers(&got, "shortest_interval");
    assert!(shortest[1] - shortest[0] <= ends[1] - ends[0]);
    assert!((number(&got, "mc_mean") - V - number(&got, "mean_minus_y")).abs() < 1e-17);
    assert_eq!(number(&got, "p"), 0.95);
}

/// AC-1: the bytes are the same for every number of threads, and others for another seed.
#[test]
fn threads_change_nothing_and_the_seed_does() {
    let w = sum();
    let bytes = |seed, threads: f64| {
        fid_canon::to_canonical_bytes(&mcm(&w, seed, &[("threads", threads), ("max_trials", 60_000.0)]).unwrap())
            .unwrap()
    };
    let one = bytes(7, 1.0);
    for threads in [2.0, 3.0, 8.0] {
        assert!(bytes(7, threads) == one, "{threads}");
    }
    assert!(bytes(8, 1.0) != one);
}

/// The sample set has the values of the kernel's own blocks, and can be read back by its digest.
#[test]
fn the_sample_set_is_that_of_the_blocks() {
    let w = sum();
    let got = mcm(&w, 7, &[("max_trials", 20_000.0), ("threads", 3.0)]).unwrap();
    let kept = w.kept.borrow().clone();
    let [bytes] = kept.as_slice() else { panic!("{}", kept.len()) };
    assert_eq!(text(&got, "samples_digest"), samples::digest(bytes).as_str());
    let set = samples::decode(bytes, samples::DEFAULT_CAP).unwrap();
    assert_eq!((set.header.trials, set.header.seed, set.header.failed), (20_000, 7, 0));
    assert_eq!(set.header.inputs_digest.as_str(), text(&got, "inputs_digest"));
    assert_eq!(set.header.profile_digest.as_str(), text(&got, "profile_digest"));
    let (model, estimates, released) = w.at_the_value();
    let table = table(&released);
    let bound = BlockModel::prepare(&model, released.manifest(), &table).unwrap();
    let plan = SamplingPlan::at(&model, &estimates).unwrap();
    let blocks = (0..2).flat_map(|block_index| {
        let spec = BlockSpec {
            model_digest: bound.model_digest(),
            inputs_digest: plan.digest(),
            seed: 7,
            block_index,
            block_size: 10_000,
        };
        run_block(&bound, &plan, &spec).unwrap().values.remove(0)
    });
    assert!(blocks.eq(set.outputs[0].iter().copied()));
}

/// AC-5: a run that ends too early says so.
#[test]
fn a_run_that_has_not_converged_is_held_back() {
    let got = mcm(&sum(), 7, &[("max_trials", 20_000.0)]).unwrap();
    assert_eq!((get(&got, "converged"), text(&got, "trials").as_str()), (&CValue::Bool(false), "20000"));
    assert!(texts(&got, "held_back_by").contains(&"not_converged".to_owned()));
}

/// A temperature with the given mean and u = 25 K. The thermal operator has no value below 0 K.
fn cold(mean: f64, kind: &str) -> World {
    let thermal =
        [("alpha", "thermal_expansion", normal(1.15e-5, 1e-6, PER_K)), ("t", "temperature", normal(mean, 25.0, K))];
    World::new(with_thermal(&[("a", kind, normal(0.0, 4e-3, M))], &thermal), &["a"])
}

/// AC-3: 1 % of the trials below 0 K are too many (2.3263 u above it), and 0.003 % are not (4 u).
#[test]
fn trials_without_a_value() {
    let w = cold(2.3263 * 25.0, "length");
    let found = |threads| mcm(&w, 7, &[("threads", threads)]).unwrap_err();
    let PropagateError::TrialFailures { first, code, count, trials } = found(1.0) else { panic!() };
    assert!(code.starts_with("algorithm_failed"), "{code}");
    assert_eq!(trials, 10_000, "the first block is enough");
    // Four standard deviations of a binomial count around 100.
    assert!((60..=140).contains(&count) && first < 2000, "{count} {first}");
    assert_eq!(found(8.0), found(1.0));

    let got = mcm(&cold(100.0, "length"), 7, &[("max_trials", 100_000.0)]).unwrap();
    let failed: u64 = text(&got, "failed_trials").parse().unwrap();
    assert!((1..=100).contains(&failed), "{failed}");
}

/// D-089 rule 5: the same few failures end the run if the moved distribution reaches below zero.
#[test]
fn no_trial_may_fail_if_a_distribution_reaches_below_zero() {
    let e = mcm(&cold(100.0, "form"), 7, &[("max_trials", 100_000.0)]).unwrap_err();
    assert!(matches!(e, PropagateError::TrialFailures { count: 1.., .. }), "{e}");
    // Without a failure the run is as good as any, and the mark does not hold it back.
    let got = mcm(&cold(293.15, "form"), 7, &[("max_trials", 20_000.0)]).unwrap();
    assert!(texts(&got, "marks").contains(&"reaches_below_zero".to_owned()));
    assert!(!texts(&got, "held_back_by").contains(&"reaches_below_zero".to_owned()));
}

/// AC-4: a call that is cancelled in its first block stops there and keeps nothing.
#[test]
fn a_cancelled_run_keeps_nothing() {
    for threads in [1.0, 4.0] {
        let mut w = sum();
        let asked = std::rc::Rc::new(Cell::new(0));
        let count = asked.clone();
        // The checks before the run ask three times at most.
        w.cancelled = Box::new(move || {
            count.set(count.get() + 1);
            count.get() > 5
        });
        assert_eq!(mcm(&w, 7, &[("threads", threads)]).unwrap_err(), PropagateError::Cancelled);
        assert!(w.kept.borrow().is_empty() && asked.get() == 6);
    }
}

/// The probes of the nonlinearity can take long for a large model, so each asks.
#[test]
fn a_cancelled_linear_propagation_stops_between_the_probes() {
    let result = ("result", CValue::Str("R-1".into()));
    let mut w = sum();
    let asked = std::rc::Rc::new(Cell::new(0));
    let count = asked.clone();
    w.cancelled = Box::new(move || {
        count.set(count.get() + 1);
        false
    });
    w.call(PROPAGATE_LPU, std::slice::from_ref(&result)).unwrap();
    let all = asked.get();
    assert!(all > 1000, "{all}");
    for stop in [1, 4, 5, 100, all - 1, all] {
        let asked = Cell::new(0);
        w.cancelled = Box::new(move || {
            asked.set(asked.get() + 1);
            asked.get() >= stop
        });
        assert_eq!(w.call(PROPAGATE_LPU, std::slice::from_ref(&result)).unwrap_err(), PropagateError::Cancelled);
    }
}

#[test]
fn parameters_are_checked() {
    let w = sum();
    for more in [
        [("max_trials", 19_999.0)],
        [("max_trials", 10_000_001.0)],
        [("threads", 0.0)],
        [("threads", 65.0)],
        [("threads", 1.5)],
        [("cap", 20_000.0)],
    ] {
        assert_eq!(mcm(&w, 7, &more).unwrap_err().code(), "bad_params", "{more:?}");
    }
    let result = ("result", CValue::Str("R-1".into()));
    assert_eq!(w.call(PROPAGATE_MCM, std::slice::from_ref(&result)).unwrap_err().code(), "bad_params", "no seed");
    let profile = ("profile", CValue::Str("mcm-profile@2".into()));
    let seed = ("seed", CValue::Num(1.0));
    assert_eq!(w.call(PROPAGATE_MCM, &[result.clone(), seed, profile]).unwrap_err().code(), "bad_params");
    assert_eq!(w.call(PROPAGATE_LPU, &[result, ("seed", CValue::Num(1.0))]).unwrap_err().code(), "bad_params");
}

/// Linear propagation is not good enough for `alpha (t - T0)` at 20 degrees, and says so; the run is.
#[test]
fn a_product_at_its_zero_needs_the_run() {
    let thermal =
        [("alpha", "thermal_expansion", normal(1e-6, 1e-6, PER_K)), ("t", "temperature", normal(293.15, 0.5, K))];
    let w = World::new(with_thermal(&[("a", "length", normal(0.0, 1e-9, M))], &thermal), &["a"]);
    let result = ("result", CValue::Str("R-1".into()));
    let lpu = w.call(PROPAGATE_LPU, &[result]).unwrap();
    assert_eq!(get(&lpu, "reportable"), &CValue::Bool(false));
    assert!(texts(&lpu, "held_back_by").contains(&"not_reportable".to_owned()));
    // By hand: L u(t) sqrt(alpha^2 + u(alpha)^2) = 5 nm sqrt(2), and 1 nm beside it.
    let want = (50e-18_f64 + 1e-18).sqrt();
    let got = mcm(&w, 7, &[("max_trials", 100_000.0)]).unwrap();
    assert!((number(&got, "u") - want).abs() < 2.0 * number(&got, "tolerance"), "{}", text(&got, "u"));
    assert!(number(&lpu, "u_c") < 0.8 * want);
}
