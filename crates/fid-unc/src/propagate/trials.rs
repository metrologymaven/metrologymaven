//! The trials of a Monte Carlo run: which blocks are evaluated, by how many threads, and when it ends.
//!
//! **The result does not depend on the threads.** A trial depends on the seed and its index only. Whole blocks
//! are looked at strictly in the order of their index, and after each the rule `mcm-adapt@1` says whether
//! another one is needed. Blocks that other threads have finished by then are thrown away.
//!
//! **A stop is quick.** A thread works in pieces of [`PIECE`] trials and looks between them whether it is still
//! needed. The caller's question whether the call was cancelled is asked about every [`LOOK`], or after
//! each piece if there is one thread. Only the last look at all values together, at the end, is longer.
//!
//! **A thread that breaks off** counts where its block would have been looked at, like any other error. If the
//! run ends before that block, nothing was lost. The caller gets an error and no panic.
//!
//! **Memory.** The values of the output are kept, 8 bytes for each trial. Those of the other outputs are kept
//! only as long as the sample set may be kept (`mcm-samples@1`).
//!
//! **Failed trials.** After each block, more than one in [`FAILURE_LIMIT`] failed trials so far ends the run
//! [unverified]. A run is not saved by later blocks, so the outcome does not depend on how long it is. If a
//! moved distribution reaches below zero, one failed trial ends it (D-089 rule 5).

use super::{unavailable, PropagateError};
use crate::model_store::RunningKernel;
use fid_kci::{AlgorithmTable, KernelManifest};
use fid_kunc::model::ValidModel;
use fid_kunc::prop::estimates::Estimates;
use fid_kunc::prop::mcm::adapt::{decide, pooled_u, AdaptProfile, AdaptStep, BlockSummary, Decision};
use fid_kunc::prop::mcm::block::{run_block, BlockModel, BlockOut, BlockSpec, SamplingPlan};
use fid_kunc::prop::mcm::interval::{summarize, McmSummary};
use fid_kunc::prop::mcm::{samples, McmError};
use fid_kunc::prop::propagate::{values_at, LpuError};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// The kernel algorithms of a run.
pub(super) const ALGORITHMS: &str = "unc.prop.mcm_block@1.0.0+unc.prop.mcm_adapt@1.0.0+unc.prop.mcm_interval@1.0.0";

/// Trials that are evaluated without looking whether to go on.
const PIECE: u64 = 500;
/// Longest time without asking whether the call was cancelled.
const LOOK: Duration = Duration::from_millis(50);
/// A run fails if more than one in so many trials has no value [unverified].
pub const FAILURE_LIMIT: u64 = 1000;
/// Most threads.
pub const MAX_THREADS: u32 = 64;

/// What to run.
pub(super) struct Plan<'a> {
    pub model: &'a ValidModel,
    pub manifest: &'a KernelManifest,
    pub kernel: &'a (dyn RunningKernel + Sync),
    pub estimates: &'a Estimates,
    pub sampling: &'a SamplingPlan,
    pub seed: u64,
    pub profile: &'a AdaptProfile,
    /// Ordinal of the output that the rule looks at.
    pub output: usize,
    pub threads: usize,
    /// The run goes on until its ends scatter by less than a third of the tolerance ([`steady`]), so that they can be
    /// compared with others by that tolerance.
    pub steady: bool,
    /// One failed trial is too many.
    pub all_have_to_work: bool,
}

/// What came of it.
pub(super) struct Run {
    /// The value of the output at the estimates.
    pub fx: f64,
    pub summary: McmSummary,
    pub step: AdaptStep,
    /// The blocks that count, in order, or `None` if they are too large to be kept.
    pub blocks: Option<Vec<BlockOut>>,
    pub failed: u64,
}

fn engine(e: McmError) -> PropagateError {
    PropagateError::Engine(LpuError::Kernel(e))
}

fn too_large<E>(_: E) -> PropagateError {
    engine(McmError::Allocation)
}

/// What is kept of a block.
struct Block {
    index: u64,
    /// The values of the output that the rule looks at.
    own: Vec<f64>,
    failed: u64,
    first: Option<(u64, String)>,
    /// The whole block, unless the sample set is too large by then.
    whole: Option<BlockOut>,
}

/// Whether the sample set of the blocks up to `index` can be kept, without its header.
fn keeps(plan: &Plan<'_>, index: u64) -> bool {
    let trials = (index + 1).saturating_mul(plan.profile.block_size());
    let outputs = plan.model.model().outputs().len() as u64;
    trials.saturating_mul(outputs).saturating_mul(8) <= samples::DEFAULT_CAP
}

/// The blocks so far.
struct Collected<'a> {
    plan: &'a Plan<'a>,
    fx: f64,
    values: Vec<f64>,
    summaries: Vec<BlockSummary>,
    /// Count, mean and standard uncertainty of each block.
    parts: Vec<(u64, f64, f64)>,
    blocks: Option<Vec<BlockOut>>,
    failed: u64,
    first: Option<(u64, String)>,
}

impl<'a> Collected<'a> {
    fn new(plan: &'a Plan<'a>, fx: f64) -> Collected<'a> {
        let (values, summaries, parts) = (Vec::new(), Vec::new(), Vec::new());
        Collected { plan, fx, values, summaries, parts, blocks: Some(Vec::new()), failed: 0, first: None }
    }

    /// Takes the next block. `Some` if it was the last one.
    fn take(&mut self, block: Block) -> Result<Option<AdaptStep>, PropagateError> {
        let plan = self.plan;
        self.failed += block.failed;
        if self.first.is_none() {
            self.first = block.first;
        }
        let trials = (block.index + 1) * plan.profile.block_size();
        if let Some((first, code)) = &self.first {
            if plan.all_have_to_work || self.failed.saturating_mul(FAILURE_LIMIT) > trials {
                return Err(PropagateError::TrialFailures {
                    first: *first,
                    code: code.clone(),
                    count: self.failed,
                    trials,
                    all_have_to_work: plan.all_have_to_work,
                });
            }
        }
        let summary = summarize(&block.own, plan.profile.p(), self.fx).map_err(engine)?;
        self.summaries.push(BlockSummary::symmetric(&summary));
        self.parts.push((summary.m, summary.mean, summary.u));
        self.values.try_reserve(block.own.len()).map_err(too_large)?;
        self.values.extend_from_slice(&block.own);
        match (&mut self.blocks, block.whole) {
            (Some(blocks), Some(whole)) => blocks.push(whole),
            (blocks, _) => *blocks = None,
        }
        let u = pooled_u(&self.parts).map_err(engine)?;
        let step = decide(plan.profile, &self.summaries, u).map_err(engine)?;
        let early = step.decision == Decision::Stop && plan.steady && !steady(&step, u, trials);
        Ok((step.decision != Decision::Continue && !early).then_some(step))
    }

    fn done(self, step: AdaptStep) -> Result<Run, PropagateError> {
        let summary = summarize(&self.values, self.plan.profile.p(), self.fx).map_err(engine)?;
        Ok(Run { fx: self.fx, summary, step, blocks: self.blocks, failed: self.failed })
    }
}

/// Whether the ends of the interval scatter by less than a third of the tolerance. The end of a 95 % interval of `n`
/// trials of a normal distribution has a standard deviation of `sqrt(0.025 * 0.975 / n) / 0.0584 = 2.67 / sqrt(n)`
/// standard uncertainties, so that takes `(8 u / tolerance)^2` trials: 26 000 to 2.6 million. A distribution with
/// longer tails would need more [unverified].
fn steady(step: &AdaptStep, u: f64, trials: u64) -> bool {
    let ratio = step.tolerance.map_or(f64::INFINITY, |t| 8.0 * u / t.delta());
    trials as f64 >= ratio * ratio
}

/// Evaluates block `index` in pieces. `None` if `stop` said so.
fn block(
    bound: &BlockModel<'_>,
    plan: &Plan<'_>,
    index: u64,
    stop: &dyn Fn() -> bool,
) -> Result<Option<Block>, McmError> {
    let size = plan.profile.block_size();
    // The trials of a piece are those of the block with the same indices only if the pieces fill the block.
    let piece = if size.is_multiple_of(PIECE) { PIECE } else { size };
    let pieces = size / piece;
    let mut out = Block { index, own: Vec::new(), failed: 0, first: None, whole: None };
    let keeps = keeps(plan, index);
    for i in 0..pieces {
        if stop() {
            return Ok(None);
        }
        let spec = BlockSpec {
            model_digest: bound.model_digest(),
            inputs_digest: plan.sampling.digest(),
            seed: plan.seed,
            block_index: index * pieces + i,
            block_size: piece,
        };
        let part = run_block(bound, plan.sampling, &spec)?;
        let own = part.values.get(plan.output).ok_or(McmError::Internal { detail: "output" })?;
        out.own.try_reserve(own.len()).map_err(|_| McmError::Allocation)?;
        out.own.extend_from_slice(own);
        out.failed += part.failed.len() as u64;
        if let (None, Some(f)) = (&out.first, part.failed.first()) {
            let detail = f.detail.map(|d| format!(": {d}")).unwrap_or_default();
            out.first = Some((f.index, format!("{}{detail}", f.code)));
        }
        match &mut out.whole {
            _ if !keeps => {}
            None => out.whole = Some(BlockOut { block_index: index, ..part }),
            Some(whole) => {
                for (all, new) in whole.values.iter_mut().zip(&part.values) {
                    all.try_reserve(new.len()).map_err(|_| McmError::Allocation)?;
                    all.extend_from_slice(new);
                }
                whole.failed.extend(part.failed);
            }
        }
    }
    Ok(Some(out))
}

/// Lends the kernel, with the model bound to it, to `run`.
fn with_model<T>(
    plan: &Plan<'_>,
    run: &mut dyn FnMut(&BlockModel<'_>, &AlgorithmTable) -> Result<T, PropagateError>,
) -> Result<T, PropagateError> {
    let mut out = None;
    let mut lent = |table: &AlgorithmTable| {
        let bound = BlockModel::prepare(plan.model, plan.manifest, table).map_err(engine);
        out = Some(bound.and_then(|bound| run(&bound, table)));
    };
    plan.kernel.with_table(&mut lent).map_err(unavailable)?;
    out.ok_or(PropagateError::Internal("the kernel was not used"))?
}

/// Runs blocks until the rule or the caller ends it.
pub(super) fn run(plan: &Plan<'_>, cancelled: &dyn Fn() -> bool) -> Result<Run, PropagateError> {
    // The same with one thread as with several: whoever panics, the caller gets an error. Nothing that a panic
    // could have left half done is used afterwards.
    catch_unwind(AssertUnwindSafe(|| run_blocks(plan, cancelled))).unwrap_or(Err(BROKE_OFF))
}

fn run_blocks(plan: &Plan<'_>, cancelled: &dyn Fn() -> bool) -> Result<Run, PropagateError> {
    let fx = with_model(plan, &mut |_, table| {
        let all = values_at(plan.model, plan.manifest, table, plan.estimates).map_err(PropagateError::Engine)?;
        all.get(plan.output).copied().ok_or(PropagateError::Internal("output"))
    })?;
    if plan.threads > 1 {
        if let Some(run) = with_threads(plan, fx, cancelled) {
            return run;
        }
    }
    // One thread, or a platform without them.
    with_model(plan, &mut |bound, _| {
        let mut collected = Collected::new(plan, fx);
        for index in 0.. {
            let one = block(bound, plan, index, cancelled).map_err(engine)?.ok_or(PropagateError::Cancelled)?;
            if let Some(end) = collected.take(one)? {
                return collected.done(end);
            }
        }
        Err(PropagateError::Internal("the rule never ends the run"))
    })
}

/// Which block is next, and how far the blocks have been looked at.
#[derive(Default)]
struct Turn {
    next: u64,
    taken: u64,
}

struct Shared {
    turn: Mutex<Turn>,
    changed: Condvar,
    stop: AtomicBool,
}

impl Shared {
    /// A thread that broke off has not left the two numbers half written.
    fn turn(&self) -> MutexGuard<'_, Turn> {
        self.turn.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn end(&self) {
        // Under the lock, so that no thread goes to sleep after it looked and before it is told.
        let _turn = self.turn();
        self.stop.store(true, Ordering::Relaxed);
        self.changed.notify_all();
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// The next block for a thread, once it is less than `ahead` blocks further than those looked at.
    fn next(&self, ahead: u64) -> Option<u64> {
        let mut turn = self.turn();
        while !self.stopped() && turn.next >= turn.taken + ahead {
            turn = self.changed.wait(turn).unwrap_or_else(|e| e.into_inner());
        }
        let index = turn.next;
        turn.next += 1;
        (!self.stopped()).then_some(index)
    }
}

/// Ends the run for all threads when the thread that looks at the blocks leaves, whatever the reason.
/// Otherwise they would wait for it for ever.
struct Ends<'a>(&'a Shared);

impl Drop for Ends<'_> {
    fn drop(&mut self) {
        self.0.end();
    }
}

/// What a thread has to say: a block, or an error and the block that is missing for it, if there is one.
type Done = (Option<u64>, Result<Block, PropagateError>);

const BROKE_OFF: PropagateError = PropagateError::Internal("a thread broke off");

/// Tells of a thread that panics.
struct Breaks<'a> {
    done: &'a Sender<Done>,
    at: Cell<Option<u64>>,
}

impl Drop for Breaks<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let _ = self.done.send((self.at.get(), Err(BROKE_OFF)));
        }
    }
}

fn work(plan: &Plan<'_>, shared: &Shared, ahead: u64, done: &Sender<Done>) {
    let breaks = Breaks { done, at: Cell::new(None) };
    let all = with_model(plan, &mut |bound, _| {
        while let Some(index) = shared.next(ahead) {
            breaks.at.set(Some(index));
            let Some(one) = block(bound, plan, index, &|| shared.stopped()).map_err(engine)? else { break };
            if done.send((Some(index), Ok(one))).is_err() {
                break;
            }
            breaks.at.set(None);
        }
        Ok(())
    });
    if let Err(e) = all {
        // Nobody else evaluates this block, so its place in the order is where the run ends.
        let _ = done.send((breaks.at.get(), Err(e)));
    }
}

/// `None` if no thread can be started.
fn with_threads(plan: &Plan<'_>, fx: f64, cancelled: &dyn Fn() -> bool) -> Option<Result<Run, PropagateError>> {
    let shared = Shared { turn: Mutex::default(), changed: Condvar::new(), stop: AtomicBool::new(false) };
    let ahead = 2 * plan.threads as u64;
    std::thread::scope(|scope| {
        let (send, receive) = channel::<Done>();
        let mut threads = Vec::new();
        for _ in 0..plan.threads {
            let (send, shared) = (send.clone(), &shared);
            let thread = std::thread::Builder::new().spawn_scoped(scope, move || work(plan, shared, ahead, &send));
            threads.extend(thread);
        }
        drop(send);
        if threads.is_empty() {
            return None;
        }
        let ends = Ends(&shared);
        let end = collect(plan, fx, cancelled, &receive, &shared);
        drop(ends);
        for thread in threads {
            // It has said what was to say. Without this the panic of a thread would be passed on.
            let _ = thread.join();
        }
        Some(end)
    })
}

/// Looks at the blocks in their order until the run ends.
fn collect(
    plan: &Plan<'_>,
    fx: f64,
    cancelled: &dyn Fn() -> bool,
    receive: &Receiver<Done>,
    shared: &Shared,
) -> Result<Run, PropagateError> {
    let mut collected = Collected::new(plan, fx);
    let (mut waiting, mut next) = (BTreeMap::new(), 0);
    // Why a thread left that had no block. The others do its work, if there are any.
    let mut left = BROKE_OFF;
    loop {
        if cancelled() {
            return Err(PropagateError::Cancelled);
        }
        match receive.recv_timeout(LOOK) {
            Ok((Some(index), one)) => waiting.insert(index, one),
            Ok((None, Ok(_))) => continue,
            Ok((None, Err(e))) => {
                left = e;
                continue;
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Err(left),
        };
        while let Some(one) = waiting.remove(&next) {
            if let Some(end) = collected.take(one?)? {
                return collected.done(end);
            }
            next += 1;
            shared.turn().taken = next;
            shared.changed.notify_all();
        }
    }
}
