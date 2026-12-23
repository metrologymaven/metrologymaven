//! `UNC.PROP.MCM.CMD` on a project in memory: the threads, the end of a run, trials without a value and a call
//! that is cancelled. The models are made of the operators of `fid-kunc`; `crates/fid-compose` runs the command
//! over the bus.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_canon::CValue;
use fid_kci::KernelError;
use fid_kunc::model::{Edge, Endpoint, OutputNode};
use fid_kunc::prop::mcm::adapt::{decide, AdaptProfile, BlockSummary, Decision, GumSuiteProfile};
use fid_kunc::prop::mcm::block::{run_block, BlockModel, BlockOut, BlockSpec, SamplingPlan};
use fid_kunc::prop::mcm::interval::summarize;
use fid_kunc::prop::mcm::samples::{self, SampleSetHeader};
use fid_kunc::{Mark, UncertaintyStatement};
use fid_types::Digest;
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

/// The blocks 0 to `n` of a run, by the kernel alone.
fn blocks(w: &World, seed: u64, n: u64) -> (Vec<BlockOut>, SamplingPlan) {
    let (model, estimates, released) = w.at_the_value();
    let table = table(&released);
    let bound = BlockModel::prepare(&model, released.manifest(), &table).unwrap();
    let plan = SamplingPlan::at(&model, &estimates).unwrap();
    let block = |block_index| {
        let (model_digest, inputs_digest) = (bound.model_digest(), plan.digest());
        run_block(&bound, &plan, &BlockSpec { model_digest, inputs_digest, seed, block_index, block_size: 10_000 })
    };
    ((0..n).map(|i| block(i).unwrap()).collect(), plan)
}

/// The digest is that of the set of the kernel's own whole blocks.
#[test]
fn the_sample_set_is_that_of_the_blocks() {
    let w = cold(100.0, "length");
    let got = mcm(&w, 7, &[("max_trials", 20_000.0), ("threads", 3.0)]).unwrap();
    let (blocks, plan) = blocks(&w, 7, 2);
    let failed: usize = blocks.iter().map(|b| b.failed.len()).sum();
    let header = SampleSetHeader {
        model_digest: plan.model_digest(),
        inputs_digest: plan.digest(),
        seed: 7,
        profile_digest: Digest::parse(&text(&got, "profile_digest")).unwrap(),
        outputs: vec!["out".into()],
        trials: 20_000,
        failed: failed as u64,
    };
    let set = samples::encode(&blocks, &header, samples::DEFAULT_CAP).unwrap();
    assert_eq!(text(&got, "samples_digest"), set.digest.as_str());
    assert_eq!(text(&got, "inputs_digest"), plan.digest().as_str());
}

/// With 500 outputs, 2 blocks have 80 MB, more than a sample set may have. The numbers are the same, because the
/// other outputs do not matter to them.
#[test]
fn other_outputs_change_no_number() {
    let mut parts = budget(&[("a", "length", normal(0.0, 3e-7, M)), ("b", "length", normal(0.0, 4e-7, M))]);
    for i in 0..499 {
        let id = format!("other{i:03}");
        parts.outputs.push(OutputNode { id: id.clone(), characteristic: None, ..parts.outputs[0].clone() });
        parts
            .edges
            .push(Edge { to: Endpoint { node: id, port: "value".into() }, ..parts.edges.last().unwrap().clone() });
    }
    let run = |w: &World| mcm(w, 7, &[("max_trials", 20_000.0)]).unwrap();
    let (one, many) = (run(&sum()), run(&World::new(parts, &["a"])));
    for key in ["u", "interval", "shortest_interval", "mc_mean", "trials", "tolerance"] {
        assert_eq!(get(&many, key), get(&one, key), "{key}");
    }
    let has = |v: &CValue| matches!(v, CValue::Obj(o) if o.contains_key("samples_digest"));
    assert!(has(&one) && !has(&many));
}

/// When the run ends and with which numbers, worked out again from the kernel's blocks and all values together.
/// `u` is next to 0.995 um, where the second digit and with it the tolerance changes by ten: there it matters that
/// the rule looks at all trials so far.
#[test]
fn the_run_ends_where_the_rule_says() {
    let w =
        World::new(budget(&[("a", "length", normal(0.0, 9.95e-7, M)), ("b", "length", normal(0.0, 1e-9, M))]), &["a"]);
    let profile = AdaptProfile::new(GumSuiteProfile::default(), 0.95, 2, 60_000).unwrap();
    let mut ends = std::collections::BTreeSet::new();
    let mut first_block_alone = 0;
    for seed in 1..=5 {
        let (blocks, _) = blocks(&w, seed, 6);
        let (mut all, mut summaries, mut first) = (Vec::new(), Vec::new(), None);
        for b in &blocks {
            let one = summarize(&b.values[0], 0.95, V).unwrap();
            summaries.push(BlockSummary::symmetric(&one));
            all.extend_from_slice(&b.values[0]);
            let whole = summarize(&all, 0.95, V).unwrap();
            let of_first = *first.get_or_insert(one.u);
            let step = decide(&profile, &summaries, whole.u).unwrap();
            let other = decide(&profile, &summaries, of_first).unwrap();
            first_block_alone += u32::from(step.decision != other.decision);
            if step.decision != Decision::Continue {
                let got = mcm(&w, seed as u32, &[("max_trials", 60_000.0)]).unwrap();
                assert_eq!(text(&got, "trials"), step.trials.to_string(), "seed {seed}");
                assert_eq!(
                    (number(&got, "u"), numbers(&got, "interval")),
                    (whole.u, vec![whole.sym.low, whole.sym.high])
                );
                ends.insert(step.trials);
                break;
            }
        }
    }
    assert!(ends.len() > 1 && first_block_alone > 0, "the seeds have to tell the rules apart: {ends:?}");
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
    let PropagateError::TrialFailures { first, code, count, trials, .. } = found(1.0) else { panic!() };
    assert!(code.starts_with("algorithm_failed"), "{code}");
    assert_eq!(trials, 10_000, "the first block is enough");
    // Four standard deviations of a binomial count around 100.
    assert!((60..=140).contains(&count) && first < 2000, "{count} {first}");
    assert_eq!(found(8.0), found(1.0));

    let got = mcm(&cold(100.0, "length"), 7, &[("max_trials", 100_000.0)]).unwrap();
    let failed: u64 = text(&got, "failed_trials").parse().unwrap();
    assert!((1..=100).contains(&failed), "{failed}");
}

/// The failures are counted over all trials so far. At 0.08 % a later block often has more than ten of them
/// while the run has not had more than 1 in 1000.
#[test]
fn failures_are_counted_over_the_whole_run() {
    let w = cold(3.156 * 25.0, "length");
    let (mut saved, mut ended) = (0, 0);
    for seed in 1..=6 {
        let failed: Vec<u64> = blocks(&w, seed, 4).0.iter().map(|b| b.failed.len() as u64).collect();
        let so_far = |i: usize| failed[..=i].iter().sum::<u64>();
        let too_many = (0..4).find(|&i| so_far(i) > 10 * (i as u64 + 1));
        let got = mcm(&w, seed as u32, &[("max_trials", 40_000.0)]);
        match (too_many, got) {
            (Some(i), Err(PropagateError::TrialFailures { count, trials, .. })) => {
                assert_eq!((count, trials), (so_far(i), 10_000 * (i as u64 + 1)), "seed {seed}");
                ended += 1;
            }
            (None, Ok(got)) => {
                let blocks = text(&got, "trials").parse::<usize>().unwrap() / 10_000;
                assert_eq!(text(&got, "failed_trials"), so_far(blocks - 1).to_string());
                saved += u32::from(failed[..blocks].iter().any(|f| *f > 10));
            }
            // The run converged before the block with too many.
            (Some(i), Ok(got)) => assert!(text(&got, "trials").parse::<usize>().unwrap() <= 10_000 * i),
            (_, got) => panic!("seed {seed}: {failed:?} {got:?}"),
        }
    }
    assert!(saved > 0 && ended > 0, "the seeds have to tell the rules apart: {saved} {ended}");
}

/// A thread that fails or panics is an error of the call or no loss, but neither a panic nor a hang.
#[test]
fn a_thread_that_breaks_off() {
    let mut w = sum();
    let whole = mcm(&w, 7, &[("max_trials", 40_000.0)]).unwrap();
    let run = |w: &World| mcm(w, 7, &[("max_trials", 40_000.0), ("threads", 4.0)]);
    // The kernel is lent first for the value at the estimates, and then to each thread.
    w.lent = Some(|n| if n == 2 { panic!("a test") } else { Ok(()) });
    assert_eq!(run(&w).unwrap(), whole, "the others do its work");
    w.lent = Some(|n| if n >= 1 { panic!("a test") } else { Ok(()) });
    assert_eq!(run(&w).unwrap_err(), PropagateError::Internal("a thread broke off"));
    w.lent = Some(|n| if n >= 1 { Err(KernelError::ManifestCoreDigestUnset) } else { Ok(()) });
    assert_eq!(run(&w).unwrap_err().code(), "kernel_unavailable");
}

/// A thread that panics in the middle of its block. The block is missing, so the run ends there with an error; the
/// other threads would wait for it for ever if nobody said whose block it was. With one thread it is the same.
///
/// A run has 4 blocks of 10 000 trials here, and 4 threads. Nobody starts a fifth block before one is finished, so the
/// first 10 000 calls are all in a block that counts. A later one can be in a block that a thread began in advance: if
/// the run ends before that block, nothing was lost, and the result has to be that of a run without a break.
#[test]
fn a_thread_that_breaks_off_in_a_block() {
    let whole = mcm(&sum(), 7, &[("max_trials", 40_000.0)]).unwrap();
    for threads in [1.0, 4.0] {
        for at in [3, 9_000, 15_000] {
            let (tell, told) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut w = sum();
                w.breaks_at = Some(at);
                let _ = tell.send(mcm(&w, 7, &[("max_trials", 40_000.0), ("threads", threads)]));
            });
            let got = told.recv_timeout(std::time::Duration::from_secs(60)).expect("it hangs or panics");
            match got {
                Ok(got) if threads > 1.0 && at > 10_000 => assert_eq!(got, whole, "{threads} {at}"),
                got => assert_eq!(got, Err(PropagateError::Internal("a thread broke off")), "{threads} {at}"),
            }
        }
    }
}

/// D-108: the uncertainty that a result has from a program that is not released is shown with what it is, also by a
/// released one.
#[test]
fn an_unreleased_uncertainty_in_force_says_so() {
    let mut w = sum();
    let file = include_bytes!("../../../fixtures/unc/stmt/valid/uec1_lpu_marks.json");
    let mut parts = UncertaintyStatement::parse_canonical(file).unwrap().to_parts();
    parts.marks = vec![Mark::KernelUnreleased];
    w.statement = Some(UncertaintyStatement::new(parts).unwrap());
    let got = w.call(PROPAGATE_LPU, &[("result", CValue::Str("R-1".into()))]).unwrap();
    assert!(texts(&got, "marks").is_empty(), "the new number is of a released kernel");
    let before = get(&got, "in_force");
    assert_eq!(text(before, "notice"), "calculated by a version that has not been released");
    assert_eq!((texts(before, "marks"), text(before, "U")), (vec!["kernel_unreleased".to_owned()], "3e-6".to_owned()));
    assert!(matches!(&got, CValue::Obj(o) if !o.contains_key("calculated_not_used")));
    // With a declaration both are there, in both commands.
    w.declare("1");
    let calls = [w.call(PROPAGATE_LPU, &[("result", CValue::Str("R-1".into()))]).unwrap(), mcm(&w, 7, &[]).unwrap()];
    for got in calls {
        assert_eq!(text(get(&got, "in_force"), "U"), "1e-6");
        let other = get(&got, "calculated_not_used");
        assert_eq!(text(other, "U"), "3e-6");
        assert_eq!(text(other, "notice"), "calculated by a version that has not been released");
    }
}

/// If the thread that looks at the blocks unwinds, the others end. Before, they waited for it for ever.
#[test]
fn a_panic_of_the_host_does_not_hang() {
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut w = sum();
        let asked = Cell::new(0);
        w.cancelled = Box::new(move || {
            asked.set(asked.get() + 1);
            if asked.get() == 6 {
                // Until the other threads have run ahead as far as they may, and sleep.
                std::thread::sleep(std::time::Duration::from_secs(8));
                panic!("a test");
            }
            false
        });
        let _ = tell.send(mcm(&w, 7, &[("threads", 4.0)]));
    });
    let got = told.recv_timeout(std::time::Duration::from_secs(60)).expect("it hangs or panics");
    assert_eq!(got.unwrap_err(), PropagateError::Internal("a thread broke off"));
}

/// D-089 rule 5: the same few failures end the run if the moved distribution reaches below zero.
#[test]
fn no_trial_may_fail_if_a_distribution_reaches_below_zero() {
    let e = mcm(&cold(100.0, "form"), 7, &[("max_trials", 100_000.0)]).unwrap_err();
    assert!(matches!(e, PropagateError::TrialFailures { count: 1.., .. }), "{e}");
    assert!(e.to_string().contains("None may fail here, because a distribution reaches below zero"), "{e}");
    // Without a failure the run is as good as any, and the mark does not hold it back.
    let got = mcm(&cold(293.15, "form"), 7, &[("max_trials", 20_000.0)]).unwrap();
    assert!(texts(&got, "marks").contains(&"reaches_below_zero".to_owned()));
    assert!(!texts(&got, "held_back_by").contains(&"reaches_below_zero".to_owned()));
}

/// AC-4: a call that is cancelled in its first block stops there.
#[test]
fn a_cancelled_run_ends() {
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
        assert_eq!(asked.get(), 6);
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
