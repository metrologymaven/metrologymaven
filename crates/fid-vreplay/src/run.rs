//! Computes the results of a package again (spec node `TRUST.REPLAY.RUN`): [`select`](crate::select) makes the plan,
//! [`kart`](crate::kart) finds the kernel, each call runs in the [`sandbox`](crate::sandbox), and
//! [`compare`](crate::compare) judges.
//!
//! # What is compared
//!
//! A kernel answers with bytes. This module reads a result only from the form [`FORM`], canonical JSON:
//!
//! ```text
//! {"decision":{"outcome","rule"},"form":"verify-result@1","status":"...",
//!  "uncertainty":{"class","expanded":{"U","k"},"method","unit"},"value":{"unit","value"}}
//! ```
//!
//! The members other than `form` and `value` are those of the ResultRecord and may be absent, which says that there
//! is none: a record that has one is then `DIVERGENT`. Numbers are compared in the recorded unit, by their bits; another
//! unit, `k` or method counts as another number, and another member of the decision as another decision. The other parts of a record (its characteristic, measurand and
//! standards) are not computed and not compared.
//!
//! An output in another form, such as that of the fits, cannot be a result here: `OUTPUT_NOT_A_RESULT`. The value in
//! the record may well follow from it, but this program does not know how.
//!
//! Every algorithm counts as D0. The packaged entry names a class, but a package must not choose how strictly it is
//! compared, and the same WASM module gives the same bits everywhere.
//!
//! # The output in the journal
//!
//! A step whose output has another digest than the entry in the journal did not give what the package says, so a result
//! that depends on it is `DIVERGENT` with [`Reason::OutputChanged`], unless a compared field already says more.
//!
//! # Values of a project
//!
//! A package with [`VALUES_PATH`] says where the values of a project are, and [`value`](crate::value) says of each
//! whether the kernel calculates it again. Its records rest on those values in a way that nothing here knows yet, so
//! each is not replayable with [`VALUES_BEHIND`]. Only a kernel that the entries and the package name can show that the
//! project is right. One that the person gives is for trials: it says something of each value, and the package stays
//! not replayable whatever it says.
//!
//! # Seeds
//!
//! An entry always has a seed, and `0` also stands for "none". The kernel refuses a seed for an algorithm that draws
//! nothing, before it computes. The call is then repeated without it.

use crate::compare::{
    aggregate, compare_package, compare_result, Decision, DecisionOutcome, Determinism, PackageOutcome, Reason, Rep1,
    ReplayContext, ResultFields, ResultInput, ResultOutcome, ResultPair,
};
use crate::kart::{KernelManifest, OfflineArtifactSource, Origin};
use crate::sandbox::{
    default_clock, CallInput, CallRequest, CallResult, Clock, Limits, Sandbox, SandboxError, MAX_CALL_BYTES,
};
use crate::select::{
    self, parse_json, plan, ArtifactSource, InputSource, KernelCall, PackageView, SelectError, Selected,
    KERNEL_MANIFEST_PATH, MAX_KERNEL_MANIFEST_BYTES, MAX_RECORDS_BYTES, MAX_SEGMENT_BYTES, NO_KERNEL_MANIFEST,
    POINTS_DIR, RECORDS_PATH, SEGMENT_PATH,
};
use crate::value::{self, judge, Answer, Call, Judgement, VALUES_PATH};
use fid_canon::{digest_bytes, parse_with_budget, parse_with_limits, CValue};
use fid_rep::{NotReplayableCause, Outcome};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

/// The `form` of an output that is a result.
pub const FORM: &str = "verify-result@1";
/// The output cannot be read as a result.
pub const OUTPUT_NOT_A_RESULT: &str = "OUTPUT_NOT_A_RESULT";
/// The journal has no output for the call, or several. A kernel gives one.
pub const OUTPUT_COUNT: &str = "OUTPUT_COUNT";
/// The time ran out before the result could be compared.
pub const BUDGET: &str = "BUDGET";
/// The answer of the kernel contradicts itself or the call.
pub const KERNEL_ANSWER: &str = "KERNEL_ANSWER";
/// The outputs that later calls need take more than [`MAX_KEPT_BYTES`].
pub const OUTPUTS_TOO_LARGE: &str = "OUTPUTS_TOO_LARGE";
/// An input is larger than a call can be.
pub const INPUT_TOO_LARGE: &str = "INPUT_TOO_LARGE";
/// The record rests on values of the project, which are judged one by one.
pub const VALUES_BEHIND: &str = "VALUES_BEHIND";
/// Most bytes of outputs that are kept for later calls.
pub const MAX_KEPT_BYTES: usize = 256 * 1024 * 1024;

/// Most bytes of the inputs of one call. In a call every byte is two digits.
pub const MAX_INPUT_BYTES: usize = MAX_CALL_BYTES / 2;
/// Longest output that is read as a result. A real one has some hundred bytes.
pub const MAX_RESULT_BYTES: usize = 16 * 1024;

const MAX_DEPTH: usize = 32;
/// Longest refusal of a kernel.
const MAX_REFUSAL_BYTES: usize = 4096;
/// Most values and names in the answer of a kernel. It has six members, and one lists the inputs.
const MAX_ANSWER_ELEMENTS: usize = 10_000;
/// Most characters of a detail that every result can have.
const MAX_DETAIL_CHARS: usize = 300;
const LATE: &str = "the time for the replay was over";
/// The reason of a kernel for a seed that the algorithm does not take.
const SEED_NOT_ACCEPTED: &str = "seed_not_accepted";

type Object = BTreeMap<String, CValue>;

/// Limits of one run. What is not set is as in the sandbox.
#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    /// Memory of the kernel, in bytes.
    pub memory_limit: Option<u64>,
    /// Time from the start, for reading the inputs and all calls. Opening the package and planning
    /// count too, but are not cut short; they have limits of their own.
    pub time_budget: Option<Duration>,
    /// Another clock than the monotonic one of the system.
    pub clock: Option<Clock>,
    /// Instead of [`MAX_KEPT_BYTES`].
    pub max_kept_bytes: Option<usize>,
    /// Instead of [`MAX_INPUT_BYTES`].
    pub max_input_bytes: Option<usize>,
}

/// What a run gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replayed {
    /// Outcomes in the order of the records, with the REP-1 table.
    pub package: PackageOutcome,
    /// For each result what is behind its reason, if there is more to say. It can hold text of the package.
    pub details: Vec<Option<String>>,
    /// The kernel artifact and where it was found; none if there was none.
    pub kernel: Option<(Digest, Origin)>,
    /// Kernel calls that the results need.
    pub calls: usize,
    /// Those of them that gave the output that the journal has.
    pub calls_same: usize,
    /// What was found of the values of the project, if the package names some.
    pub values: Option<Judgement>,
}

struct Available(bool);

impl ArtifactSource for Available {
    fn is_available(&self, _: &Digest) -> bool {
        self.0
    }
}

/// Why there is nothing to compare: the code, and what is behind it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Lost {
    code: String,
    detail: String,
}

impl Lost {
    fn new(code: &str, detail: impl Into<String>) -> Lost {
        Lost { code: code.to_string(), detail: detail.into() }
    }

    fn sandbox(e: &SandboxError) -> Lost {
        let name = e.code.as_str();
        Lost::new(&format!("SANDBOX_{}", name.strip_prefix("sandbox.").unwrap_or(name)), e.to_string())
    }
}

/// Replays a package whose container and manifest were checked.
///
/// # Errors
/// The package cannot be read, or a member that is needed is malformed. No result is judged then.
pub fn run(
    pkg: &mut dyn PackageView,
    source: &OfflineArtifactSource,
    rep1: &Rep1,
    options: &Options,
) -> Result<Replayed, SelectError> {
    if has_values(pkg) {
        return run_values(pkg, source, rep1, options, None);
    }
    let time = Time::new(options);
    let manifest = pkg.read_member(KERNEL_MANIFEST_PATH, MAX_KERNEL_MANIFEST_BYTES).map_err(SelectError::Package)?;
    let kernel = manifest.map(|bytes| {
        let m = KernelManifest::parse(&bytes).map_err(|e| e.to_string())?;
        let found = source.get(&m, Some(&mut *pkg)).map_err(|e| e.to_string())?;
        m.wasm32_wasip1_digest.map(|d| (found, d)).ok_or_else(String::new)
    });
    // Without a manifest SELECT says what is missing.
    let (kernel, why) = match kernel {
        Some(Ok(k)) => (Some(k), String::new()),
        // It can hold text of the package, and stands beside every result.
        Some(Err(why)) => (None, why.chars().take(MAX_DETAIL_CHARS).collect()),
        None => (None, String::new()),
    };
    let selection = plan(pkg, &Available(kernel.is_some()))?;
    let packaged = packaged_facts(pkg, &selection.results)?;

    // The module has the digest that the packaged manifest names.
    let judge = Judge { rep1, context: ReplayContext { same_manifest: true, same_platform_class: true } };
    let calls = &selection.plan.calls;
    let mut results: Vec<Option<(ResultOutcome, String)>> = Vec::with_capacity(selection.results.len());
    let mut of_call: BTreeMap<usize, Vec<(usize, &str)>> = BTreeMap::new();
    for (i, selected) in selection.results.iter().enumerate() {
        results.push(match selected {
            Selected::Replayable { record_id, calls, .. } => {
                of_call.entry(calls.last().copied().unwrap_or(usize::MAX)).or_default().push((i, record_id));
                None
            }
            Selected::NotReplayable(n) => {
                let more = n.reason == select::Reason::KernelUnavailable && !why.is_empty();
                let detail = if more { format!("{}; {why}", n.detail) } else { n.detail.clone() };
                judge.lost(&n.record_id, n.reason.as_str()).map(|r| (r, detail))
            }
        });
    }

    let mut done = Vec::with_capacity(calls.len());
    if let (Some(((module, _), digest)), false) = (&kernel, calls.is_empty()) {
        let points = pkg.members().into_iter().filter(|m| m.path.starts_with(POINTS_DIR));
        let mut runner = Runner {
            points: points.map(|m| (m.sha256, m.path)).collect(),
            uses: uses(calls),
            kept: BTreeMap::new(),
            kept_bytes: 0,
            most_kept: options.max_kept_bytes.unwrap_or(MAX_KEPT_BYTES),
            most_input: options.max_input_bytes.unwrap_or(MAX_INPUT_BYTES),
            engine: Engine::new(module, *digest, options, time),
        };
        for (i, call) in calls.iter().enumerate() {
            let records = of_call.remove(&i).unwrap_or_default();
            let (one, facts) = runner.step(pkg, i, call, &done, !records.is_empty())?;
            // At once, so that what was compared stays when the time is over; that takes little time, because a
            // result has at most MAX_RESULT_BYTES. One after the other: many records can name
            // one call, and copies of its output would add up.
            for (at, id) in records {
                let recorded = packaged.get(id).ok_or_else(|| malformed(id))?;
                if let Some(slot) = results.get_mut(at) {
                    *slot = judge.result(id, recorded, &facts, one.changed);
                }
            }
            done.push(one);
        }
    }

    let mut package = compare_package(rep1, &judge.context, &[]);
    let mut details = Vec::with_capacity(results.len());
    for (selected, result) in selection.results.iter().zip(results) {
        // A result without a call cannot be: SELECT gives none. It would count as not replayed.
        let none = || judge.lost(selected.record_id(), KERNEL_ANSWER).map(|r| (r, "no call".to_string()));
        if let Some((result, detail)) = result.or_else(none) {
            package.results.push(result);
            details.push(Some(detail).filter(|d| !d.is_empty()));
        }
    }
    package.outcome = aggregate(&package.results.iter().map(|r| r.outcome).collect::<Vec<_>>());
    Ok(Replayed {
        package,
        details,
        kernel: kernel.map(|((_, origin), digest)| (digest, origin)),
        calls: calls.len(),
        calls_same: done.iter().filter(|d| d.same).count(),
        values: None,
    })
}

/// Whether the package names values of a project.
pub fn has_values(pkg: &dyn PackageView) -> bool {
    pkg.members().iter().any(|m| m.path == VALUES_PATH)
}

/// Calculates the values of a project again that the package names. `given` is a kernel of the person, for a trial.
///
/// # Errors
/// As [`run`].
pub fn run_values(
    pkg: &mut dyn PackageView,
    source: &OfflineArtifactSource,
    rep1: &Rep1,
    options: &Options,
    given: Option<&[u8]>,
) -> Result<Replayed, SelectError> {
    let time = Time::new(options);
    let mut read = |path: &str, max: u64| pkg.read_member(path, max).map_err(SelectError::Package);
    let rows = read(VALUES_PATH, value::MAX_VALUES_BYTES)?.unwrap_or_default();
    let segment = read(SEGMENT_PATH, MAX_SEGMENT_BYTES)?.unwrap_or_default();
    let records = read(RECORDS_PATH, MAX_RECORDS_BYTES)?.map_or(Ok(Vec::new()), |b| record_ids(&b))?;
    let named = pkg.kernel_manifest_digest();
    let packaged;
    let (module, why) = match given {
        Some(bytes) => (Some((bytes, sha256(bytes), Origin::Given)), String::new()),
        None if named == NO_KERNEL_MANIFEST => (None, "the package names none".to_string()),
        None => match packaged_kernel(pkg, source)? {
            Ok((bytes, digest, origin)) => {
                packaged = bytes;
                (Some((&packaged[..], digest, origin)), String::new())
            }
            Err(why) => (None, why),
        },
    };
    let mut asked = Asked {
        engine: module.map(|(bytes, digest, _)| Engine::new(bytes, digest, options, time)),
        time,
        trial: given.is_some(),
        named,
        why,
        calls: 0,
    };
    let judgement = judge(&rows, &segment, &mut asked)?;
    let calls = asked.calls;

    let judge = Judge { rep1, context: ReplayContext { same_manifest: true, same_platform_class: true } };
    let mut package = compare_package(rep1, &judge.context, &[]);
    package.results = records.iter().filter_map(|id| judge.lost(id, VALUES_BEHIND)).collect();
    let mut outcomes: Vec<Outcome> = package.results.iter().map(|r| r.outcome).collect();
    outcomes.extend(judgement.values.iter().map(value_outcome));
    if given.is_some() {
        // Neither praise nor blame: this kernel is not the one that the project names.
        outcomes = vec![NOT_REPLAYABLE];
    }
    package.outcome = aggregate(&outcomes);
    Ok(Replayed {
        details: vec![None; package.results.len()],
        package,
        kernel: module.map(|(_, digest, origin)| (digest, origin)),
        calls,
        calls_same: judgement.values.iter().filter(|v| matches!(v.answer, Answer::Same { .. })).count(),
        values: Some(judgement),
    })
}

const NOT_REPLAYABLE: Outcome = Outcome::NotReplayable(NotReplayableCause::Other);

/// What a value counts as for the package.
pub fn value_outcome(v: &value::Judged) -> Outcome {
    match (&v.answer, v.later) {
        (Answer::Other { .. } | Answer::Contradiction { .. }, _) | (Answer::Same { .. }, Some(_)) => Outcome::Divergent,
        (Answer::Same { .. }, None) => Outcome::Identical,
        (Answer::Cannot(_), _) => NOT_REPLAYABLE,
    }
}

type Packaged = Result<(Vec<u8>, Digest, Origin), String>;

/// The module of the kernel that the package names, or why there is none.
fn packaged_kernel(pkg: &mut dyn PackageView, source: &OfflineArtifactSource) -> Result<Packaged, SelectError> {
    let bytes = pkg.read_member(KERNEL_MANIFEST_PATH, MAX_KERNEL_MANIFEST_BYTES).map_err(SelectError::Package)?;
    let Some(bytes) = bytes else { return Ok(Err("the package has no kernel manifest".into())) };
    if sha256(&bytes) != pkg.kernel_manifest_digest() {
        return Err(select::bad(
            KERNEL_MANIFEST_PATH,
            "kernel_manifest_digest",
            "does not hash to the package manifest's kernel_manifest_digest",
        ));
    }
    let cut = |why: String| why.chars().take(MAX_DETAIL_CHARS).collect::<String>();
    let found = KernelManifest::parse(&bytes).map_err(|e| e.to_string()).and_then(|m| {
        let (module, origin) = source.get(&m, Some(&mut *pkg)).map_err(|e| e.to_string())?;
        let digest = m.wasm32_wasip1_digest.ok_or("the kernel manifest has no WebAssembly module")?;
        Ok((module, digest, origin))
    });
    Ok(found.map_err(cut))
}

/// The IDs of the records, each once.
fn record_ids(bytes: &[u8]) -> Result<Vec<String>, SelectError> {
    let CValue::Arr(records) = parse_json(RECORDS_PATH, bytes)? else {
        return Err(select::bad(RECORDS_PATH, "shape", "not an array"));
    };
    let mut seen = BTreeSet::new();
    for r in &records {
        let id = select::get_str(RECORDS_PATH, select::as_obj(RECORDS_PATH, r, "record")?, "id", "record_field")?;
        if !seen.insert(id) {
            return Err(select::bad(RECORDS_PATH, "duplicate_record_id", format!("{id:?}")));
        }
    }
    Ok(seen.into_iter().map(str::to_string).collect())
}

/// The kernel for the values of a project.
struct Asked<'a> {
    engine: Option<Engine<'a>>,
    time: Time,
    /// The person gave it, so it does not matter what the entries name.
    trial: bool,
    /// The kernel that the package names.
    named: Digest,
    /// Why there is no engine.
    why: String,
    calls: usize,
}

impl value::Kernel for Asked<'_> {
    fn output(&mut self, call: &Call) -> Result<Vec<u8>, value::Reason> {
        if !self.trial {
            if call.kernel == NO_KERNEL_MANIFEST {
                return Err(value::Reason::KernelUnnamed);
            }
            if call.kernel != self.named {
                return Err(value::Reason::KernelUnavailable("the package has another one".into()));
            }
        }
        let Some(engine) = &mut self.engine else {
            return Err(value::Reason::KernelUnavailable(self.why.clone()));
        };
        self.calls += 1;
        let request = CallRequest {
            algorithm: call.algorithm.clone(),
            params: call.params.clone(),
            seed: call.seed,
            inputs: vec![CallInput::new(call.input.clone())],
        };
        let over = self.time;
        engine.answer(&request).map_err(|l| {
            if l.code == BUDGET || over.over() {
                return value::Reason::Late;
            }
            let more = if l.detail.is_empty() { String::new() } else { format!(", {}", l.detail) };
            value::Reason::Kernel(format!("{}{more}", l.code))
        })
    }

    fn over(&self) -> bool {
        self.time.over()
    }
}

struct Judge<'a> {
    rep1: &'a Rep1,
    context: ReplayContext,
}

impl Judge<'_> {
    /// The outcome of a result that nothing can be said about.
    fn lost(&self, id: &str, code: &str) -> Option<ResultOutcome> {
        let input = ResultInput::NotReplayable { record_id: id.to_string(), reason: code.to_string() };
        compare_package(self.rep1, &self.context, &[input]).results.pop()
    }

    /// `changed` is the entry whose output is another one than that of its call.
    fn result(
        &self,
        id: &str,
        recorded: &Facts,
        again: &Result<Facts, Lost>,
        changed: Option<Digest>,
    ) -> Option<(ResultOutcome, String)> {
        let (mut result, mut detail) = match again {
            Ok(again) => (compare_result(self.rep1, &self.context, &pair(id, recorded, again)), String::new()),
            Err(l) => (self.lost(id, &l.code)?, l.detail.clone()),
        };
        if let Some(entry) = changed {
            let but = if detail.is_empty() { String::new() } else { format!("; {detail}") };
            detail = format!("entry {entry} has another output than its call gives{but}");
            if result.outcome != Outcome::Divergent {
                result.outcome = Outcome::Divergent;
                result.first_diff = None;
                result.reason = Some(Reason::OutputChanged);
            }
        }
        Some((result, detail))
    }
}

// ------------------------------------------------------------------ calls

/// How often the output of each call is an input of a later one.
fn uses(calls: &[KernelCall]) -> Vec<usize> {
    let mut uses = vec![0; calls.len()];
    for source in calls.iter().flat_map(|c| &c.sources) {
        if let InputSource::Call { call, .. } = source {
            if let Some(n) = uses.get_mut(*call) {
                *n += 1;
            }
        }
    }
    uses
}

/// A call that was tried.
struct Done {
    /// Why there is no output.
    lost: Option<Lost>,
    /// Whether the output is the one in the journal.
    same: bool,
    /// The first entry, of this call and those before it, whose output is another one.
    changed: Option<Digest>,
}

struct Runner<'a> {
    /// The packaged inputs by their digest.
    points: BTreeMap<Digest, String>,
    /// How many calls still need the output of each call.
    uses: Vec<usize>,
    /// Those outputs.
    kept: BTreeMap<usize, Vec<u8>>,
    /// Their bytes together.
    kept_bytes: usize,
    most_kept: usize,
    most_input: usize,
    engine: Engine<'a>,
}

impl Runner<'_> {
    /// Tries `call`. What the output says is only read if `is_result`.
    fn step(
        &mut self,
        pkg: &mut dyn PackageView,
        index: usize,
        call: &KernelCall,
        done: &[Done],
        is_result: bool,
    ) -> Result<(Done, Result<Facts, Lost>), SelectError> {
        let before = call.sources.iter().filter_map(|s| match s {
            InputSource::Call { call, .. } => done.get(*call),
            InputSource::Packaged(_) => None,
        });
        let changed = before.clone().find_map(|d| d.changed);
        let lost = before.clone().find_map(|d| d.lost.clone());
        let output = match lost {
            Some(l) => Err(l),
            // Before the inputs are read: that takes time too.
            None if self.engine.time.over() => Err(Lost::new(BUDGET, LATE)),
            None => match self.inputs(pkg, call)? {
                Ok(inputs) => self.engine.output(call, inputs),
                Err(l) => Err(l),
            },
        };
        self.release(call);
        let output = output.and_then(|bytes| {
            let needed = self.uses.get(index).is_some_and(|n| *n > 0);
            if needed && self.kept_bytes.saturating_add(bytes.len()) > self.most_kept {
                return Err(Lost::new(OUTPUTS_TOO_LARGE, "the outputs that later calls need are too large"));
            }
            Ok((bytes, needed))
        });
        Ok(match output {
            Err(l) => (Done { lost: Some(l.clone()), same: false, changed }, Err(l)),
            Ok((bytes, needed)) => {
                let same = call.outputs.first() == Some(&sha256(&bytes));
                let unread = || Err(Lost::new(OUTPUT_NOT_A_RESULT, "no result names this call"));
                let facts = if is_result { output_facts(&bytes) } else { unread() };
                if needed {
                    self.kept_bytes += bytes.len();
                    self.kept.insert(index, bytes);
                }
                (Done { lost: None, same, changed: changed.or((!same).then_some(call.entry_hash)) }, facts)
            }
        })
    }

    /// Forgets the outputs that only `call` still needed.
    fn release(&mut self, call: &KernelCall) {
        for source in &call.sources {
            if let InputSource::Call { call, .. } = source {
                if let Some(n) = self.uses.get_mut(*call) {
                    *n = n.saturating_sub(1);
                    if *n == 0 {
                        self.kept_bytes -= self.kept.remove(call).map_or(0, |b| b.len());
                    }
                }
            }
        }
    }

    fn inputs(
        &self,
        pkg: &mut dyn PackageView,
        call: &KernelCall,
    ) -> Result<Result<Vec<CallInput>, Lost>, SelectError> {
        let mut inputs = Vec::with_capacity(call.sources.len());
        let mut size = 0_usize;
        for source in &call.sources {
            let bytes = match source {
                InputSource::Call { call, .. } => self.kept.get(call).cloned(),
                InputSource::Packaged(digest) => match self.points.get(digest) {
                    None => None,
                    Some(path) => match pkg.read_member(path, self.most_input as u64) {
                        Ok(bytes) => bytes,
                        Err(e) if e.code == "pkg.limit" => return Ok(Err(Lost::new(INPUT_TOO_LARGE, e.detail))),
                        Err(e) => return Err(SelectError::Package(e)),
                    },
                },
            };
            let Some(bytes) = bytes else { return Ok(Err(Lost::new(KERNEL_ANSWER, "an input is not there"))) };
            size = size.saturating_add(bytes.len());
            if size > self.most_input {
                return Ok(Err(Lost::new(INPUT_TOO_LARGE, "the inputs of a call are too large together")));
            }
            inputs.push(CallInput::new(bytes));
        }
        Ok(Ok(inputs))
    }
}

/// When the time is over. It begins with the run.
#[derive(Debug, Clone, Copy)]
struct Time {
    clock: Option<Clock>,
    /// None without a clock; the sandbox then refuses the budget.
    end: Option<Duration>,
}

impl Time {
    fn new(options: &Options) -> Time {
        let clock = options.clock.or_else(default_clock);
        let budget = options.time_budget.or(Limits::default().wall_clock);
        Time { clock, end: clock.zip(budget).and_then(|(now, budget)| now().checked_add(budget)) }
    }

    fn over(&self) -> bool {
        self.left().is_some_and(|left| left.is_zero())
    }

    fn left(&self) -> Option<Duration> {
        self.clock.zip(self.end).map(|(now, end)| end.saturating_sub(now()))
    }
}

/// The kernel, loaded at the first call.
struct Engine<'a> {
    module: &'a [u8],
    digest: Digest,
    limits: Limits,
    time: Time,
    sandbox: Option<Result<Sandbox, Lost>>,
}

impl<'a> Engine<'a> {
    fn new(module: &'a [u8], digest: Digest, options: &Options, time: Time) -> Engine<'a> {
        let mut limits = Limits::default();
        limits.memory_bytes = options.memory_limit.unwrap_or(limits.memory_bytes);
        limits.wall_clock = options.time_budget.or(limits.wall_clock);
        Engine { module, digest, limits, time, sandbox: None }
    }

    /// The output that the kernel gives for `call`.
    fn output(&mut self, call: &KernelCall, inputs: Vec<CallInput>) -> Result<Vec<u8>, Lost> {
        if call.outputs.len() != 1 {
            return Err(Lost::new(
                OUTPUT_COUNT,
                format!("entry {} has {} outputs", call.entry_hash, call.outputs.len()),
            ));
        }
        let mut request =
            CallRequest { algorithm: call.algorithm_id.clone(), params: call.params_bytes(), seed: call.seed, inputs };
        let mut answer = self.ask(&request)?;
        if request.seed == Some(0) && refusal(&answer).is_some_and(|r| r.1.as_deref() == Some(SEED_NOT_ACCEPTED)) {
            request.seed = None;
            answer = self.ask(&request)?;
        }
        read(&answer, &call.algorithm_id)
    }

    /// The output for a call whose seed is known.
    fn answer(&mut self, request: &CallRequest) -> Result<Vec<u8>, Lost> {
        let answer = self.ask(request)?;
        read(&answer, &request.algorithm)
    }

    fn ask(&mut self, request: &CallRequest) -> Result<CallResult, Lost> {
        let late = || Lost::new(BUDGET, LATE);
        if self.time.over() {
            return Err(late());
        }
        if self.sandbox.is_none() {
            // What is left of it; the sandbox counts from its first call.
            self.limits.wall_clock = self.time.left().or(self.limits.wall_clock);
            let loaded = Sandbox::load_with_digest(self.module, &self.digest, self.limits);
            self.sandbox = Some(match (loaded, self.time.clock) {
                (Ok(sandbox), Some(clock)) => Ok(sandbox.with_clock(clock)),
                (Ok(sandbox), None) => Ok(sandbox),
                (Err(e), _) => Err(Lost::sandbox(&e)),
            });
        }
        let answer = match &mut self.sandbox {
            Some(Ok(sandbox)) => sandbox.call(request),
            Some(Err(l)) => return Err(l.clone()),
            None => return Err(Lost::new(KERNEL_ANSWER, "no kernel")),
        };
        answer.map_err(|e| if self.time.over() { late() } else { Lost::sandbox(&e) })
    }
}

fn read(answer: &CallResult, algorithm: &str) -> Result<Vec<u8>, Lost> {
    if let Some((code, reason)) = refusal(answer) {
        let detail = reason.map_or_else(String::new, |r| format!("the kernel says {r}"));
        return Err(Lost::new(&format!("KERNEL_{code}"), detail));
    }
    read_answer(answer, algorithm)
        .ok_or_else(|| Lost::new(KERNEL_ANSWER, "the answer of the kernel does not fit the call"))
}

/// Code and reason, if the kernel refused the call. A name that is none becomes [`KERNEL_ANSWER`]'s.
fn refusal(answer: &CallResult) -> Option<(String, Option<String>)> {
    let CallResult::KernelError { bytes, .. } = answer else { return None };
    let named =
        |s: &str| !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.".contains(&b));
    let member = |o: &Object, k: &str| match o.get(k) {
        Some(CValue::Str(s)) if named(s) => Some(s.clone()),
        _ => None,
    };
    let unnamed = || ("ANSWER".to_string(), None);
    match parse_with_limits(bytes, MAX_REFUSAL_BYTES, MAX_DEPTH) {
        Ok(CValue::Obj(o)) => Some(member(&o, "error").map_or_else(unnamed, |code| (code, member(&o, "reason")))),
        _ => Some(unnamed()),
    }
}

/// The output bytes of a result envelope.
fn read_answer(answer: &CallResult, algorithm: &str) -> Option<Vec<u8>> {
    let bytes = answer.bytes();
    let parsed = parse_with_budget(bytes, bytes.len(), MAX_DEPTH, MAX_ANSWER_ELEMENTS);
    let CValue::Obj(o) = parsed.ok()? else { return None };
    let output = unhex(text(&o, "output")?)?;
    let fits = text(&o, "algorithm") == Some(algorithm) && text(&o, "output_digest") == Some(sha256(&output).as_str());
    fits.then_some(output)
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    let (pairs, []) = s.as_bytes().as_chunks::<2>() else { return None };
    pairs.iter().map(|[a, b]| Some(digit(*a)? << 4 | digit(*b)?)).collect()
}

fn sha256(bytes: &[u8]) -> Digest {
    Digest::from_bytes(digest_bytes(bytes).0)
}

// ------------------------------------------------------------------ results

/// The computed part of a record or of an output.
#[derive(Debug, Clone, PartialEq)]
struct Facts {
    value: Option<f64>,
    /// The other members of `value`: the unit.
    value_in: Object,
    class: u8,
    expanded: Option<f64>,
    /// The other members of `uncertainty`: unit, method and `k`.
    uncertainty_in: Object,
    decision: Option<Decision>,
    /// The other members of `decision`.
    decision_in: Object,
    status: String,
}

fn text<'a>(o: &'a Object, key: &str) -> Option<&'a str> {
    match o.get(key) {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}

/// An `f64` as `0x` and 16 hex digits.
fn take_number(o: &mut Object, key: &str) -> Option<Option<f64>> {
    let Some(v) = o.remove(key) else { return Some(None) };
    let CValue::Str(s) = v else { return None };
    let digits = s.strip_prefix("0x").filter(|d| d.len() == 16 && d.bytes().all(|b| b.is_ascii_hexdigit()))?;
    Some(Some(f64::from_bits(u64::from_str_radix(digits, 16).ok()?)))
}

/// `None` if a member is not what it has to be.
fn facts(o: &Object) -> Option<Facts> {
    let part = |key: &str| match o.get(key) {
        None => Some(Object::new()),
        Some(CValue::Obj(p)) => Some(p.clone()),
        Some(_) => None,
    };
    let mut value_in = part("value")?;
    let value = take_number(&mut value_in, "value")?;
    let mut uncertainty_in = part("uncertainty")?;
    let class = match (o.contains_key("uncertainty"), uncertainty_in.remove("class")) {
        (false, _) => 0,
        (true, Some(CValue::Str(s))) => {
            ["UEC-0", "UEC-1", "UEC-2", "UEC-3"].iter().position(|c| *c == s).and_then(|n| u8::try_from(n).ok())?
        }
        _ => return None,
    };
    let expanded = match uncertainty_in.get_mut("expanded") {
        None => None,
        Some(CValue::Obj(e)) => take_number(e, "U")?,
        Some(_) => return None,
    };
    let mut decision_in = part("decision")?;
    decision_in.retain(|k, _| k != "rule" && k != "outcome");
    let decision = match o.get("decision") {
        None => None,
        Some(CValue::Obj(d)) => Some(Decision {
            rule_id: text(d, "rule")?.to_string(),
            outcome: DecisionOutcome::parse(text(d, "outcome")?)?,
        }),
        Some(_) => return None,
    };
    let status = match o.get("status") {
        None => String::new(),
        Some(CValue::Str(s)) => s.clone(),
        Some(_) => return None,
    };
    Some(Facts { value, value_in, class, expanded, uncertainty_in, decision, decision_in, status })
}

fn output_facts(bytes: &[u8]) -> Result<Facts, Lost> {
    let not = |why: &str| Lost::new(OUTPUT_NOT_A_RESULT, why);
    let Ok(CValue::Obj(o)) = parse_with_limits(bytes, MAX_RESULT_BYTES, MAX_DEPTH) else {
        return Err(not("the output is no JSON object, or longer than a result can be"));
    };
    if text(&o, "form") != Some(FORM) {
        return Err(not("the output has another form than the one this program reads"));
    }
    facts(&o).filter(|f| f.value.is_some()).ok_or_else(|| not("the output lacks a value, or a part of it is malformed"))
}

fn malformed(record_id: &str) -> SelectError {
    SelectError::Malformed {
        member: RECORDS_PATH.to_string(),
        reason: "record_fields",
        detail: format!("value, uncertainty, decision or status of {record_id:?}"),
    }
}

/// What the package says of the results that can be replayed.
fn packaged_facts(pkg: &mut dyn PackageView, results: &[Selected]) -> Result<BTreeMap<String, Facts>, SelectError> {
    let wanted: BTreeSet<&str> =
        results.iter().filter(|r| matches!(r, Selected::Replayable { .. })).map(Selected::record_id).collect();
    let mut all = BTreeMap::new();
    let bytes = pkg.read_member(RECORDS_PATH, MAX_RECORDS_BYTES).map_err(SelectError::Package)?.unwrap_or_default();
    // SELECT has read them, so this is an array of objects with an ID.
    let CValue::Arr(records) = parse_json(RECORDS_PATH, &bytes)? else { return Ok(all) };
    for record in &records {
        let CValue::Obj(o) = record else { continue };
        if let Some(id) = text(o, "id").filter(|id| wanted.contains(id)) {
            all.insert(id.to_string(), facts(o).ok_or_else(|| malformed(id))?);
        }
    }
    Ok(all)
}

fn pair(record_id: &str, packaged: &Facts, recomputed: &Facts) -> ResultPair {
    let fields = |f: &Facts| ResultFields {
        value: f.value,
        uec: f.class,
        expanded_uncertainty: f.expanded,
        decision: f.decision.clone(),
        status: f.status.clone(),
    };
    let mut again = fields(recomputed);
    // A number in another unit, or with another factor, is not the recorded one. The comparator sees only numbers, so
    // it gets one where the record has none, and none where it has one.
    let other = |recorded: Option<f64>| if recorded.is_some() { None } else { Some(0.0) };
    if packaged.value_in != recomputed.value_in {
        again.value = other(packaged.value);
    }
    if packaged.uncertainty_in != recomputed.uncertainty_in {
        again.expanded_uncertainty = other(packaged.expanded);
    }
    // Without a decision there are no other members of it, so this gives a difference whichever side has more.
    if packaged.decision.is_some() && packaged.decision_in != recomputed.decision_in {
        again.decision = None;
    }
    ResultPair {
        record_id: record_id.to_string(),
        determinism: Determinism::D0,
        // Chooses a row of REP-1, which no D0 result needs.
        quantity_kind: "length".to_string(),
        limit: None,
        packaged: fields(packaged),
        recomputed: again,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    /// A small answer of many values would take much memory as a tree.
    #[test]
    fn an_answer_of_many_values_is_none() {
        let answer = |more: &str| {
            let digest = sha256(b"x");
            let text =
                format!(r#"{{"algorithm":"a","input_digests":[{more}],"output":"78","output_digest":"{digest}"}}"#);
            read_answer(&CallResult::Envelope(text.into_bytes()), "a")
        };
        assert_eq!(answer(&vec!["\"d\""; 4096].join(",")), Some(b"x".to_vec()));
        assert_eq!(answer(&vec!["0"; MAX_ANSWER_ELEMENTS].join(",")), None);
    }
}
