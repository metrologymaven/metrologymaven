//! The trials of a Monte Carlo run: which blocks are evaluated, by how many threads, and when it ends.
//!
//! **The result does not depend on the threads.** A trial depends on the seed and its index only. Whole blocks
//! are looked at strictly in the order of their index, and after each the rule `mcm-adapt@1` says whether
//! another one is needed. Blocks that other threads have finished by then are thrown away.
//!
//! **A stop is quick.** A thread works in pieces of [`PIECE`] trials and looks between them whether it is still
//! needed. The caller's question whether the call was cancelled is asked at least every [`LOOK`], or after
//! each piece if there is one thread.
//!
//! **Failed trials.** After each block, more than one in [`FAILURE_LIMIT`] failed trials so far ends the run
//! [unverified]. A run is not saved by later blocks, so the outcome does not depend on how long it is. If a
//! moved distribution reaches below zero, one failed trial ends it (D-089 rule 5).

use super::{unavailable, PropagateError};
use crate::model_store::RunningKernel;
use fid_kci::{AlgorithmTable, KernelManifest};
use fid_kunc::model::ValidModel;
use fid_kunc::prop::estimates::Estimates;
use fid_kunc::prop::mcm::adapt::{decide, AdaptProfile, AdaptStep, BlockSummary, Decision};
use fid_kunc::prop::mcm::block::{run_block, BlockModel, BlockOut, BlockSpec, SamplingPlan};
use fid_kunc::prop::mcm::interval::{summarize, McmSummary};
use fid_kunc::prop::mcm::McmError;
use fid_kunc::prop::propagate::{values_at, LpuError};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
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
    /// One failed trial is too many.
    pub all_have_to_work: bool,
}

/// What came of it.
pub(super) struct Run {
    /// The value of the output at the estimates.
    pub fx: f64,
    pub summary: McmSummary,
    pub step: AdaptStep,
    /// The blocks that count, in order.
    pub blocks: Vec<BlockOut>,
    pub failed: u64,
}

fn engine(e: McmError) -> PropagateError {
    PropagateError::Engine(LpuError::Kernel(e))
}

fn too_large<E>(_: E) -> PropagateError {
    engine(McmError::Allocation)
}

/// The blocks so far.
struct Collected<'a> {
    plan: &'a Plan<'a>,
    fx: f64,
    /// The values of the output, sorted.
    values: Vec<f64>,
    summaries: Vec<BlockSummary>,
    blocks: Vec<BlockOut>,
    failed: u64,
    first: Option<(u64, String)>,
}

impl<'a> Collected<'a> {
    fn new(plan: &'a Plan<'a>, fx: f64) -> Collected<'a> {
        let (values, summaries, blocks) = (Vec::new(), Vec::new(), Vec::new());
        Collected { plan, fx, values, summaries, blocks, failed: 0, first: None }
    }

    /// Takes the next block. `Some` if it was the last one.
    fn take(&mut self, block: BlockOut) -> Result<Option<(McmSummary, AdaptStep)>, PropagateError> {
        let (p, plan) = (self.plan.profile.p(), self.plan);
        self.failed += block.failed.len() as u64;
        if self.first.is_none() {
            self.first = block.failed.first().map(|f| {
                let detail = f.detail.map(|d| format!(": {d}")).unwrap_or_default();
                (f.index, format!("{}{detail}", f.code))
            });
        }
        let trials = (block.block_index + 1) * plan.profile.block_size();
        if let Some((first, code)) = &self.first {
            if plan.all_have_to_work || self.failed.saturating_mul(FAILURE_LIMIT) > trials {
                return Err(PropagateError::TrialFailures {
                    first: *first,
                    code: code.clone(),
                    count: self.failed,
                    trials,
                });
            }
        }
        let own = block.values.get(plan.output).ok_or(PropagateError::Internal("output"))?;
        self.summaries.push(BlockSummary::symmetric(&summarize(own, p, self.fx).map_err(engine)?));
        self.values.try_reserve(own.len()).map_err(too_large)?;
        self.values.extend_from_slice(own);
        // What is there is sorted already, so this only merges.
        self.values.sort_by(f64::total_cmp);
        let summary = summarize(&self.values, p, self.fx).map_err(engine)?;
        let step = decide(plan.profile, &self.summaries, summary.u).map_err(engine)?;
        self.blocks.push(block);
        Ok((step.decision != Decision::Continue).then_some((summary, step)))
    }

    fn done(self, (summary, step): (McmSummary, AdaptStep)) -> Run {
        Run { fx: self.fx, summary, step, blocks: self.blocks, failed: self.failed }
    }
}

/// Evaluates block `index` in pieces. `None` if `stop` said so.
fn block(
    bound: &BlockModel<'_>,
    plan: &Plan<'_>,
    index: u64,
    stop: &dyn Fn() -> bool,
) -> Result<Option<BlockOut>, McmError> {
    let size = plan.profile.block_size();
    // The trials of a piece are those of the block with the same indices only if the pieces fill the block.
    let piece = if size.is_multiple_of(PIECE) { PIECE } else { size };
    let pieces = size / piece;
    let mut whole: Option<BlockOut> = None;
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
        match &mut whole {
            None => whole = Some(BlockOut { block_index: index, ..part }),
            Some(whole) => {
                for (all, new) in whole.values.iter_mut().zip(&part.values) {
                    all.try_reserve(new.len()).map_err(|_| McmError::Allocation)?;
                    all.extend_from_slice(new);
                }
                whole.failed.extend(part.failed);
            }
        }
    }
    Ok(whole)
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
                return Ok(collected.done(end));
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

/// Ends the run for everybody when a thread leaves, whatever the reason.
struct Leaves<'a>(&'a Shared);

impl Drop for Leaves<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.end();
        }
    }
}

type Done = (u64, Result<BlockOut, PropagateError>);

fn work(plan: &Plan<'_>, shared: &Shared, ahead: u64, done: &Sender<Done>) {
    let _leaves = Leaves(shared);
    let mut last = 0;
    let all = with_model(plan, &mut |bound, _| {
        while let Some(index) = shared.next(ahead) {
            last = index;
            let Some(one) = block(bound, plan, index, &|| shared.stopped()).map_err(engine)? else { break };
            if done.send((index, Ok(one))).is_err() {
                break;
            }
        }
        Ok(())
    });
    if let Err(e) = all {
        // Nobody else evaluates this block, so its place in the order is where the run ends.
        let _ = done.send((last, Err(e)));
    }
}

/// `None` if no thread can be started.
fn with_threads(plan: &Plan<'_>, fx: f64, cancelled: &dyn Fn() -> bool) -> Option<Result<Run, PropagateError>> {
    let shared = Shared { turn: Mutex::default(), changed: Condvar::new(), stop: AtomicBool::new(false) };
    let ahead = 2 * plan.threads as u64;
    std::thread::scope(|scope| {
        let (send, receive) = channel::<Done>();
        let mut started = 0;
        for _ in 0..plan.threads {
            let (send, shared) = (send.clone(), &shared);
            let thread = std::thread::Builder::new().spawn_scoped(scope, move || work(plan, shared, ahead, &send));
            started += u32::from(thread.is_ok());
        }
        drop(send);
        if started == 0 {
            return None;
        }
        let mut collected = Collected::new(plan, fx);
        let mut waiting = BTreeMap::new();
        let mut next = 0;
        let end = 'run: loop {
            if cancelled() {
                break Err(PropagateError::Cancelled);
            }
            match receive.recv_timeout(LOOK) {
                Ok((index, one)) => waiting.insert(index, one),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break Err(PropagateError::Internal("a thread broke off")),
            };
            while let Some(one) = waiting.remove(&next) {
                match one.and_then(|one| collected.take(one)) {
                    Ok(None) => next += 1,
                    Ok(Some(end)) => break 'run Ok(end),
                    Err(e) => break 'run Err(e),
                }
                shared.turn().taken = next;
                shared.changed.notify_all();
            }
        };
        shared.end();
        Some(end.map(|end| collected.done(end)))
    })
}
