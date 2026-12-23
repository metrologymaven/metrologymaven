//! The runs of an agent (decision D-072): each is carried out on a thread of its own, with the port of the
//! session, so that no call has to wait for its end. An agent's program gives up a call after a minute or so,
//! and a run may take longer, or ask something in between.
//!
//! [`AgentPort`] answers a command that starts a run or a batch when it has ended, when it asks something, or
//! after [`PATIENCE`], whichever comes first. In the last two cases the answer has the member `going`
//! ([`fid_run::play::going`]). Meanwhile `program.get_run_state`, `program.show_batch`, `program.answer_step`
//! and `program.cancel_run` are answered here in the same way; the project has one port, which the run holds,
//! so every other command is refused until then. Once the run has ended the port is back, and the journal
//! answers.
//!
//! An answer to a question is a command of the agent's own, on the branch of the run ([`OperatorStep::submit`]):
//! the entry says that the agent entered it.
//!
//! When the session ends while a program runs, the run is cancelled and its outcome written first.

use crate::control::CallControl;
use crate::runs::{is_run, RunDesk};
use fid_bus::error::{BusError, Detail, InternalReason, PreconditionReason};
use fid_bus::port::to_api_error;
use fid_bus_api::{ApiError, ApiReply, ApiStage, BusCall, BusPort, CancelFlag, ChannelInfo};
use fid_canon::CValue;
use fid_mcp::modes::worker::RunningCall;
use fid_program::interp::{OperatorInputError, RunEvent};
use fid_run::play::answer::{field_errors, OperatorStep, ANSWER_STEP};
use fid_run::play::control::RunControl;
use fid_run::play::going::{going, question, state_of, CANCEL_RUN};
use fid_run::play::live::{BatchNow, RowNow, RunInfo, StepNow};
use fid_run::{run_branch, Live, Progress, RunHost};
use fid_types::PrincipalKind;
use std::collections::BTreeMap;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const GET_STATE: &str = "program.get_run_state@1";
const SHOW_BATCH: &str = "program.show_batch@1";
const RUN: &str = "program.run@1";
/// How long a call waits for a run before it says how far the run is.
pub const PATIENCE: Duration = Duration::from_secs(20);
const TICK: Duration = Duration::from_millis(10);

type Port = Box<dyn BusPort + Send>;

/// What the run has told so far.
#[derive(Default)]
struct Now {
    control: Option<RunControl>,
    run: Option<Arc<RunInfo>>,
    step: Option<StepNow>,
    /// The step that waits and what it asks.
    question: Option<(CValue, CValue, CValue)>,
    /// The answer to it, not looked at yet: step, place in the loops, answer.
    given: Option<(CValue, CValue, CValue)>,
    /// What became of the answer.
    taken: Option<Result<(), String>>,
    /// The batch, as its command gives it.
    batch: Option<CValue>,
}

/// What the thread of the run and the session share.
#[derive(Clone, Default)]
pub(crate) struct Shared(Arc<Mutex<Now>>);

impl Shared {
    /// A panic elsewhere leaves only values behind that are whole.
    fn now(&self) -> MutexGuard<'_, Now> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// The desk of the runs of an agent: it notes what they tell and hands in the answers.
impl RunHost for Shared {
    fn event(&mut self, _: &RunEvent, _: Option<Progress>) {}

    fn wait(&mut self, _: &str) {
        std::thread::sleep(TICK);
    }

    fn operator(&mut self, step: &mut OperatorStep<'_>) -> bool {
        let Some(asked) = step.descriptor().map(|d| question(step.key(), d)) else { return true };
        let (id, path) = (member(&asked, "step_id"), member(&asked, "iteration_path"));
        let given = {
            let mut now = self.now();
            if step.is_cancelled() {
                now.question = None;
                return true;
            }
            now.question = Some((id.clone(), path.clone(), asked));
            now.given.take()
        };
        let Some((for_step, in_pass, answer)) = given else {
            std::thread::sleep(TICK);
            return true;
        };
        let taken = if (for_step, in_pass) == (id, path) {
            step.submit(&answer).map_err(|e| match &e {
                OperatorInputError::AnswerInvalid(errors) => format!("answer_invalid: {}", field_errors(errors)),
                other => other.to_string(),
            })
        } else {
            Err("not_waiting: the run waits at another step, or in another pass".to_owned())
        };
        let mut now = self.now();
        if taken.is_ok() {
            now.question = None;
        }
        now.taken = Some(taken);
        true
    }

    fn show(&mut self, live: Live) {
        let mut now = self.now();
        match live {
            Live::Run(run) => (now.run, now.step) = (Some(run), None),
            Live::Step(step) => now.step = Some(step),
            Live::Batch(batch) => now.batch = Some(rows(&batch)),
            Live::Done(_) | Live::Ended(_) => {}
        }
    }
}

impl RunDesk for Shared {
    fn control(&mut self) -> RunControl {
        let control = RunControl::new();
        *self.now() = Now { control: Some(control.clone()), ..Now::default() };
        control
    }
}

/// The batch as its commands answer, as far as it is.
fn rows(batch: &BatchNow) -> CValue {
    let or_null = |t: Option<String>| t.map_or(CValue::Null, CValue::Str);
    let row = |r: &RowNow| {
        CValue::Obj(BTreeMap::from([
            ("attempts".to_owned(), CValue::Arr(Vec::new())),
            ("error".to_owned(), or_null(r.why.as_ref().map(|w| w.text.clone()))),
            ("index".to_owned(), CValue::Num(r.row.saturating_sub(1) as f64)),
            ("run_id".to_owned(), or_null(r.run_id.map(|id| id.to_string()))),
            ("serial".to_owned(), or_null(r.serial.clone())),
            ("state".to_owned(), text(r.state.as_str())),
        ]))
    };
    CValue::Obj(BTreeMap::from([
        ("batch_id".to_owned(), text(&batch.batch_id.to_string())),
        ("runs".to_owned(), CValue::Arr(batch.rows.iter().map(row).collect())),
    ]))
}

fn member(v: &CValue, key: &str) -> CValue {
    if let CValue::Obj(o) = v {
        o.get(key).cloned().unwrap_or(CValue::Null)
    } else {
        CValue::Null
    }
}

/// `v` with `key`.
fn with(v: CValue, key: &str, value: CValue) -> CValue {
    let mut o = if let CValue::Obj(o) = v { o } else { BTreeMap::new() };
    o.insert(key.to_owned(), value);
    CValue::Obj(o)
}

fn text(v: &str) -> CValue {
    CValue::Str(v.to_owned())
}

/// The run on its thread.
struct Going {
    done: Receiver<(Port, ApiReply)>,
    /// The command that started it.
    command: String,
}

/// The port of an agent (module docs).
pub(crate) struct AgentPort {
    /// `None` while a run has it.
    port: Option<Port>,
    going: Option<Going>,
    shared: Shared,
    /// The call that the client waits for.
    asked: CallControl,
    /// What the port itself runs: that call, or a run that goes on after it was answered.
    runs: CallControl,
    channel: ChannelInfo,
    kind: PrincipalKind,
    lost: ApiError,
    patience: Duration,
}

/// How long it takes until a call is answered.
enum Until {
    /// The run has ended with this reply to the command that started it.
    Ended(ApiReply),
    /// It asks something, or the time is over.
    Now,
}

impl AgentPort {
    /// `runs` is the control of `port`.
    pub(crate) fn new(port: Port, shared: Shared, runs: CallControl, lost: ApiError, patience: Duration) -> AgentPort {
        let (channel, kind) = (port.channel(), port.principal_kind());
        let asked = CallControl::default();
        let told = asked.clone();
        runs.set_report(Box::new(move |fraction, stage| told.report(fraction, stage)));
        AgentPort { port: Some(port), going: None, shared, asked, runs, channel, kind, lost, patience }
    }

    /// What other threads may do with the call that the client waits for. Once a call is answered, a late wish to
    /// stop it touches no run that goes on: `program.cancel_run` ends that.
    pub(crate) fn control(&self) -> CallControl {
        self.asked.clone()
    }

    /// The port begins something that the client can stop as long as it waits for this call.
    fn begin(&self) {
        self.runs.begin();
        let runs = self.runs.clone();
        self.asked.on_cancel(move || {
            runs.cancel();
        });
    }

    fn refuse(&self, what: &str) -> ApiReply {
        let e = BusError::Precondition(PreconditionReason::False, Detail::new(what));
        ApiReply::Failed(to_api_error(&e, ApiStage::Handler).unwrap_or_else(|_| self.lost.clone()))
    }

    /// Whether the run has ended, and with what. The port is back then.
    fn ended(&mut self) -> Option<ApiReply> {
        let reply = match self.going.as_ref()?.done.try_recv() {
            Ok((port, reply)) => {
                self.port = Some(port);
                self.runs.end();
                reply
            }
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                let e = BusError::Internal(InternalReason::HandlerFailed, Detail::new("the run ended without a word"));
                ApiReply::Failed(to_api_error(&e, ApiStage::Handler).unwrap_or_else(|_| self.lost.clone()))
            }
        };
        self.going = None;
        Some(reply)
    }

    /// Waits until there is something to say. A run says who it is before that; what starts one takes no
    /// longer than reading its files.
    /// `stop` is the wish of whoever waits for the start of the run; it counts only that long.
    fn until(&mut self, stop: Option<&dyn CancelFlag>) -> Until {
        let end = Instant::now() + self.patience;
        let mut stop = stop;
        loop {
            if stop.is_some_and(CancelFlag::is_cancelled) {
                stop = None;
                self.runs.cancel();
            }
            if let Some(reply) = self.ended() {
                return Until::Ended(reply);
            }
            {
                let now = self.shared.now();
                let told = now.run.is_some();
                if told && now.given.is_none() && (now.question.is_some() || Instant::now() >= end) {
                    return Until::Now;
                }
            }
            std::thread::sleep(TICK);
        }
    }

    fn start(&mut self, call: &BusCall, cancel: &dyn CancelFlag) -> ApiReply {
        let Some(port) = self.port.take() else { return ApiReply::Failed(self.lost.clone()) };
        *self.shared.now() = Now::default();
        self.begin();
        let (send, done) = channel();
        // The port comes back out of the slot if there is no thread for it.
        let slot = Arc::new(Mutex::new(Some(port)));
        let (its, asked) = (Arc::clone(&slot), call.clone());
        let started = std::thread::Builder::new().name("program run".to_owned()).spawn(move || {
            let port = its.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
            let Some(mut port) = port else { return };
            let reply = port.call(&asked);
            let _ = send.send((port, reply));
        });
        if let Err(e) = started {
            self.port = slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
            return self.refuse(&format!("no thread for the run: {e}"));
        }
        self.going = Some(Going { done, command: call.command.as_str().to_owned() });
        match self.until(Some(cancel)) {
            Until::Ended(reply) => reply,
            Until::Now => self.told(self.start_so_far(call.command.as_str())),
        }
    }

    fn told(&self, result: CValue) -> ApiReply {
        ApiReply::Computed { result: Some(result) }
    }

    /// The member `going` as of now.
    fn going(&self) -> CValue {
        let now = self.shared.now();
        let asked = now.question.as_ref().map(|(_, _, q)| q);
        now.run.as_ref().map_or(CValue::Null, |run| going(run, now.step.as_ref(), asked))
    }

    /// The answer of the command that started the run, before the run has ended.
    fn start_so_far(&self, command: &str) -> CValue {
        let going = self.going();
        let now = self.shared.now();
        let so_far = match (&now.batch, &now.run) {
            (Some(batch), _) if command != RUN => batch.clone(),
            (_, Some(run)) => CValue::Obj(BTreeMap::from([
                ("branch".to_owned(), text(&run_branch(run.run_id))),
                ("program_digest".to_owned(), text(run.program_digest.as_str())),
                ("program_version".to_owned(), run.program_version.map_or(CValue::Null, |v| CValue::Num(f64::from(v)))),
                ("run_id".to_owned(), text(&run.run_id.to_string())),
                ("stage".to_owned(), text(&run.stage)),
            ])),
            _ => CValue::Null,
        };
        with(so_far, "going", going)
    }

    /// `result` with how far the run is now, or with its end.
    fn carried(&mut self, result: CValue) -> ApiReply {
        match self.until(None) {
            Until::Now => {
                let going = self.going();
                self.told(with(result, "going", going))
            }
            Until::Ended(ApiReply::Committed { entry, result: end }) => {
                let result = Some(with(result, "result", end.unwrap_or(CValue::Null)));
                ApiReply::Committed { entry, result }
            }
            Until::Ended(other) => other,
        }
    }

    /// A call while a run is going on.
    fn beside(&mut self, call: &BusCall) -> ApiReply {
        let command = call.command.as_str();
        let (run, batch) = {
            let now = self.shared.now();
            (now.run.clone(), now.batch.clone())
        };
        let Some(run) = run else { return self.refuse("run_going: a run is about to start; ask again") };
        let id = text(&run.run_id.to_string());
        let mine = !call.dry_run && member(&call.params, "run") == id;
        match command {
            GET_STATE if mine => {
                if let Until::Ended(_) = self.until(None) {
                    return self.call(call);
                }
                let now = self.shared.now();
                let state = state_of(&run, now.step.as_ref(), now.question.as_ref().map(|(_, _, q)| q));
                drop(now);
                self.told(state)
            }
            SHOW_BATCH if !call.dry_run && batch.is_some() => {
                let wanted = member(&call.params, "batch");
                let batch = batch.unwrap_or(CValue::Null);
                if wanted != CValue::Null && wanted != member(&batch, "batch_id") {
                    return self.busy(&run);
                }
                if let Until::Ended(_) = self.until(None) {
                    return self.call(call);
                }
                let command = self.going.as_ref().map(|g| g.command.clone()).unwrap_or_default();
                self.told(self.start_so_far(&command))
            }
            ANSWER_STEP if mine => {
                let p = |k: &str| member(&call.params, k);
                {
                    let mut now = self.shared.now();
                    if now.question.is_none() {
                        drop(now);
                        return self
                            .refuse("not_waiting: the run asks nothing now; program.get_run_state says how far it is");
                    }
                    now.taken = None;
                    now.given = Some((p("step_id"), p("iteration_path"), p("answer")));
                }
                if let Err(what) = self.taken() {
                    return self.refuse(&what);
                }
                self.carried(CValue::Obj(BTreeMap::from([
                    ("run".to_owned(), id),
                    ("step_id".to_owned(), p("step_id")),
                ])))
            }
            CANCEL_RUN if mine => {
                let control = self.shared.now().control.clone();
                if let Some(control) = control {
                    control.cancel();
                }
                self.shared.now().question = None;
                self.carried(CValue::Obj(BTreeMap::from([("run".to_owned(), id)])))
            }
            _ => self.busy(&run),
        }
    }

    /// Waits until the run has looked at the answer: at once, for it waits for nothing else.
    fn taken(&mut self) -> Result<(), String> {
        loop {
            if let Some(taken) = self.shared.now().taken.take() {
                return taken;
            }
            let closed = |g: &Going| matches!(g.done.try_recv(), Err(TryRecvError::Disconnected));
            if self.going.as_ref().is_none_or(closed) {
                return Err("not_waiting: the run has ended".to_owned());
            }
            std::thread::sleep(TICK);
        }
    }

    fn busy(&self, run: &RunInfo) -> ApiReply {
        self.refuse(&format!(
            "run_going: the run {} is going on, and this session takes only program.get_run_state, program.answer_step \
             and program.cancel_run for it until it has ended",
            run.run_id
        ))
    }
}

impl BusPort for AgentPort {
    fn channel(&self) -> ChannelInfo {
        self.port.as_ref().map_or_else(|| self.channel.clone(), |p| p.channel())
    }

    fn principal_kind(&self) -> PrincipalKind {
        self.port.as_ref().map_or(self.kind, |p| p.principal_kind())
    }

    fn confirm_human(&mut self) -> Result<(), ApiError> {
        self.port.as_mut().map_or_else(|| Err(self.lost.clone()), |p| p.confirm_human())
    }

    fn call_cancellable(&mut self, call: &BusCall, cancel: Arc<dyn CancelFlag>) -> ApiReply {
        // What a run gave that ended meanwhile is in the journal.
        let _ = self.ended();
        if self.going.is_some() {
            return self.beside(call);
        }
        if is_run(call) {
            return self.start(call, &*cancel);
        }
        self.begin();
        let reply = self
            .port
            .as_mut()
            .map_or_else(|| ApiReply::Failed(self.lost.clone()), |p| p.call_cancellable(call, cancel));
        self.runs.end();
        reply
    }
}

impl Drop for AgentPort {
    fn drop(&mut self) {
        let Some(going) = self.going.take() else { return };
        self.runs.cancel();
        // The run may not have made its control yet.
        loop {
            if let Some(control) = &self.shared.now().control {
                control.cancel();
            }
            match going.done.recv_timeout(TICK) {
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                _ => return,
            }
        }
    }
}
