//! Commands and jobs over the control channel (spec node `AUTO.CTRL.EXEC`).
//!
//! The operations of an authenticated connection:
//!
//! - `commands.list`: every command of the manifest, whether this session may call it now, and if
//!   not why ([`DisabledReason`]). Event `{kind: "commands", commands: [...]}`;
//! - `command.execute` and `command.dry_run`, `params = {command, params, key, attempt}`: one call
//!   through the bus. Replies: event `{kind: "accepted", job}` as soon as the bus accepts it, events
//!   `{kind: "progress", fraction, stage}`, then exactly one envelope;
//! - `jobs.list`: the calls of this session. Event `{kind: "jobs", jobs: [...]}`;
//! - `job.cancel`, `params = {command, params: {job}, key, attempt}`: asks to cancel one of them. Its
//!   reply is the final envelope of the cancelled call.
//!
//! **Who calls.** Every connection gets one session of the app's bus ([`ExecHost::open`]), which has
//! to be an `agent`: a session of any other kind answers nothing. Whatever a client says of itself
//! in a request is not read. The bus decides what an agent may do, as over MCP. Two things are
//! refused before it is asked: a command that is never offered to an agent (M1, S1, A0, or one that
//! changes the file roots), and a raw path.
//!
//! **Keys.** A key names one call for the length of the session. A request that carries the key of
//! an earlier one, real or dry run, waits for that one and never runs anything
//! (REQ-AUTO.CTRL.EXEC-008), so a request that is sent again cannot commit twice and a dry run
//! cannot be turned into the real thing.
//!
//! Each connection has one worker thread, which owns the session and the [`Tracker`] that classifies
//! how its calls end. When the connection ends its session does too: no request that still waits is
//! begun, and the connection counts as open until the call that is inside the bus has ended, so
//! nothing of a client runs after `Server::stop` has returned.

use crate::client::{CANCEL_OP, DRY_RUN_OP, EXECUTE_OP};
use crate::msg::{coded_error_event, ReplyBody, Request};
use crate::server::{Connection, Handler, Replies};
use fid_canon::CValue;
use fid_surface::jobs::{
    BusEvent, BusRequest, BusTransport, InstantClock, InvocationId, KeySource, ProgressSubscriber, ProgressUpdate,
    SendError, State, SystemKeySource, Tracker, MAX_WAIT,
};
use fid_surface::roots::{admit, is_root_config, PrincipalKind as RootsPrincipal};
use fid_surface::{Envelope, ErrorCode, McpProjection, Projection, SurfaceProjection};
use fid_types::{CommandId, PrincipalKind, SideEffect};
use fid_uuid::Uuid;
use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Lists the commands.
pub const LIST_COMMANDS_OP: &str = "commands.list";
/// Lists the calls of the session.
pub const LIST_JOBS_OP: &str = "jobs.list";
/// Requests of one connection that wait for its worker.
const QUEUE: usize = 256;
/// Finished calls whose result a session keeps for a request that comes again.
pub const MAX_KEPT: usize = 256;
/// Calls of one session. A key is never forgotten, so that none runs twice; a session that has used
/// this many has to connect again.
pub const MAX_CALLS: usize = 65_536;
/// How often the worker looks at running calls.
const POLL: Duration = Duration::from_millis(2);

/// Why a command cannot be called now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisabledReason {
    /// `class_not_allowed`, `human_only`, `not_offered` or `precondition_failed`.
    pub code: String,
    /// The class, or the message key of the precondition that fails.
    pub detail: String,
}

/// One session of the app's bus. Its `send` must come back at once, also for a command that takes
/// long: while it runs, the connection reports nothing and cancels nothing.
pub trait ExecSession: BusTransport + Send {
    /// What the bus takes this session for.
    fn principal_kind(&self) -> PrincipalKind;

    /// Whether a precondition of `command` that does not depend on parameters fails now. Runs and
    /// commits nothing.
    fn blocked(&mut self, _command: &CommandId) -> Option<DisabledReason> {
        None
    }
}

/// Opens the sessions of the connections.
pub trait ExecHost: Send + Sync {
    /// A new session of an `agent`.
    fn open(&self) -> Result<Box<dyn ExecSession>, String>;
}

/// The [`Handler`] of an app whose bus runs the commands of `projection`.
pub struct ExecHandler {
    host: Arc<dyn ExecHost>,
    projection: Arc<Projection>,
    wait: Duration,
}

impl fmt::Debug for ExecHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExecHandler").field("manifest", &self.projection.manifest_digest).finish_non_exhaustive()
    }
}

impl ExecHandler {
    pub fn new(host: Arc<dyn ExecHost>, projection: Projection) -> ExecHandler {
        ExecHandler { host, projection: Arc::new(projection), wait: MAX_WAIT }
    }

    /// How long the tracker waits before the worker, which looks every few milliseconds, asks it to wait on. No
    /// call ends by it unless it is so short that the worker cannot keep up.
    pub fn with_wait(self, wait: Duration) -> ExecHandler {
        ExecHandler { wait, ..self }
    }
}

fn error(code: &str, message: &str) -> ReplyBody {
    ReplyBody::Event(coded_error_event(code, message))
}

impl Handler for ExecHandler {
    fn handle(&self, _req: &Request) -> ReplyBody {
        error("unknown_op", "the app could open no session for this connection")
    }

    fn connect(&self, over: &Arc<AtomicBool>) -> Option<Box<dyn Connection>> {
        let session = self.host.open().ok()?;
        // Fail closed: nothing that is not an agent may act here.
        if session.principal_kind() != PrincipalKind::Agent {
            return None;
        }
        let (tx, rx) = sync_channel(QUEUE);
        let (projection, wait) = (Arc::clone(&self.projection), self.wait);
        let closed = Arc::clone(over);
        let theirs = Arc::clone(&closed);
        let busy = Arc::new(AtomicBool::new(false));
        let tells = Arc::clone(&busy);
        let worker = thread::Builder::new()
            .name("fid-ctrl-exec".into())
            .spawn(move || Worker::new(session, projection, wait).run(&rx, &theirs, &tells))
            .ok()?;
        Some(Box::new(Queued { requests: Some(tx), closed, busy, worker: Some(worker) }))
    }

    fn manifest_digest(&self) -> Option<String> {
        Some(self.projection.manifest_digest.as_str().to_string())
    }
}

/// Hands the requests of a connection to its worker. Dropping it ends the worker and waits for it.
struct Queued {
    requests: Option<SyncSender<(Request, Replies)>>,
    /// The client is gone or the server stops. The worker looks at it before each call.
    closed: Arc<AtomicBool>,
    /// A request waits or a call runs.
    busy: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for Queued {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        // Wakes a worker that waits for a request.
        self.requests = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Connection for Queued {
    fn request(&mut self, req: Request, replies: Replies) {
        // A refusal the client may count on: nothing of the request ran.
        let Some(requests) = &self.requests else { return };
        self.busy.store(true, Ordering::SeqCst);
        let refused = match requests.try_send((req, replies)) {
            Ok(()) => return,
            Err(TrySendError::Full((_, replies)) | TrySendError::Disconnected((_, replies))) => replies,
        };
        let _ = refused.send(error("unknown_op", "the session takes no more requests"));
    }

    fn is_busy(&self) -> bool {
        // A worker that ended before its time answers nothing more, so nobody waits for it.
        self.busy.load(Ordering::SeqCst) && self.worker.as_ref().is_some_and(|w| !w.is_finished())
    }
}

/// A [`BusTransport`] over the boxed session.
struct Session(Box<dyn ExecSession>);

impl BusTransport for Session {
    fn send(&mut self, request: &BusRequest) -> Result<(), SendError> {
        self.0.send(request)
    }

    fn recv(&mut self) -> Option<BusEvent> {
        self.0.recv()
    }
}

/// One call of the session.
struct Call {
    command: CommandId,
    dry_run: bool,
    /// `None` once it has ended.
    id: Option<InvocationId>,
    job: Option<Uuid>,
    /// The requests that wait for its end.
    waiting: Vec<Replies>,
    /// Its final envelope, while that is kept.
    end: Option<Envelope>,
}

struct Worker {
    tracker: Tracker<Session, InstantClock, SystemKeySource>,
    projection: Arc<Projection>,
    /// By the key the client gave.
    calls: BTreeMap<Uuid, Call>,
    /// The keys of the calls whose envelope is kept, oldest first.
    kept: VecDeque<Uuid>,
    /// The IDs of refused calls.
    ids: SystemKeySource,
    wait: Duration,
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn object(pairs: &[(&str, CValue)]) -> CValue {
    CValue::Obj(pairs.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect())
}

fn accepted(job: Uuid) -> ReplyBody {
    ReplyBody::Event(object(&[("job", text(&job.to_string())), ("kind", text("accepted"))]))
}

fn envelope(e: Envelope) -> ReplyBody {
    ReplyBody::Envelope(Box::new(e))
}

fn str_of<'a>(o: &'a BTreeMap<String, CValue>, key: &str) -> Option<&'a str> {
    match o.get(key) {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}

/// Why an agent can never call `command`, whatever the state of the project.
fn never(command: &SurfaceProjection) -> Option<DisabledReason> {
    let class = command.side_effect;
    let reason = |code: &str, detail: &str| Some(DisabledReason { code: code.into(), detail: detail.into() });
    match class {
        SideEffect::M1 | SideEffect::S1 => reason("class_not_allowed", class.as_str()),
        // The class alone closes nothing (D-072), but a definition may keep such a command from every agent.
        SideEffect::A0 if command.mcp_projection == McpProjection::None => reason("class_not_allowed", class.as_str()),
        _ if is_root_config(command) => reason("not_offered", "is for the person or the administrator of the computer"),
        _ => None,
    }
}

impl Worker {
    fn new(session: Box<dyn ExecSession>, projection: Arc<Projection>, wait: Duration) -> Worker {
        let tracker = Tracker::new(Session(session), InstantClock::new(), SystemKeySource::new());
        Worker { tracker, projection, calls: BTreeMap::new(), kept: VecDeque::new(), ids: SystemKeySource::new(), wait }
    }

    /// Serves until the connection ends, and then cancels what still runs. Nobody is left to do it, and a
    /// cancellation that the client sent as its last word may not have been read.
    fn run(mut self, requests: &Receiver<(Request, Replies)>, closed: &AtomicBool, busy: &AtomicBool) {
        self.serve(requests, closed, busy);
        // A call that the bus has only just accepted can be cancelled by its job.
        self.listen(&mut ());
        for id in self.calls.values().filter_map(|c| c.id) {
            let _ = self.tracker.request_cancel(id);
        }
    }

    /// Reads what the bus said. A call ends when the bus ends it, however long that takes: one that the tracker gave
    /// up would run on, and neither its client nor the end of the connection could cancel it.
    fn listen(&mut self, progress: &mut dyn ProgressSubscriber) {
        for id in self.calls.values().filter_map(|c| c.id) {
            let _ = self.tracker.extend(id, self.wait);
        }
        self.tracker.pump(progress);
    }

    fn serve(&mut self, requests: &Receiver<(Request, Replies)>, closed: &AtomicBool, busy: &AtomicBool) {
        loop {
            let running = self.calls.values().any(|c| c.id.is_some());
            busy.store(running, Ordering::SeqCst);
            let next = if running {
                requests.recv_timeout(POLL)
            } else {
                requests.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            if closed.load(Ordering::SeqCst) {
                return;
            }
            match next {
                Ok((req, replies)) => {
                    // The request may have come between the look at the calls and the store above.
                    busy.store(true, Ordering::SeqCst);
                    self.request(&req, replies);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.pump();
        }
    }

    fn request(&mut self, req: &Request, replies: Replies) {
        let answer = match req.op.as_str() {
            EXECUTE_OP => self.call(req, replies.clone(), false),
            DRY_RUN_OP => self.call(req, replies.clone(), true),
            CANCEL_OP => self.cancel(req, replies.clone()),
            LIST_COMMANDS_OP => Some(self.list_commands()),
            LIST_JOBS_OP => Some(self.list_jobs()),
            _ => Some(error("unknown_op", "the app does not know this operation")),
        };
        if let Some(answer) = answer {
            // A client that is gone gets no answer; its connection ends by itself.
            let _ = replies.send(answer);
        }
    }

    /// Adds `replies` to those that wait for the call `key`, or answers at once if it has ended.
    fn wait(call: &mut Call, replies: Replies) -> Option<ReplyBody> {
        if let Some(job) = call.job {
            let _ = replies.send(accepted(job));
        }
        if call.id.is_some() {
            call.waiting.push(replies);
            return None;
        }
        Some(envelope(call.end.clone().unwrap_or_else(|| {
            let mut gone = Envelope::bare(call.command.as_str(), fid_surface::Outcome::NoReply);
            gone.job_id = call.job.map(|j| j.to_string());
            gone
        })))
    }

    fn call(&mut self, req: &Request, replies: Replies, dry_run: bool) -> Option<ReplyBody> {
        let malformed = |what: &str| Some(error("malformed_message", what));
        let CValue::Obj(o) = &req.params else { return malformed("params must be an object") };
        let Some(key) = str_of(o, "key").and_then(|k| Uuid::parse(k).ok()) else {
            return malformed("key must be a UUID");
        };
        if let Some(call) = self.calls.get_mut(&key) {
            return Worker::wait(call, replies);
        }
        let Some(command) = str_of(o, "command").and_then(|c| CommandId::parse(c).ok()) else {
            return malformed("command must be name@major");
        };
        let params = match o.get("params") {
            Some(p @ CValue::Obj(_)) => p.clone(),
            _ => return malformed("the command's params must be an object"),
        };
        if self.calls.len() >= MAX_CALLS {
            return Some(error("unknown_op", "the session has made too many calls; connect again"));
        }
        // From here on the key is used up, also for a refusal.
        let id = command.as_str();
        let refusal = match self.projection.commands.iter().find(|c| c.command_id == command) {
            None => Some(Envelope::failed(id, ErrorCode::NotFound, "the app has no such command", None)),
            Some(known) => match never(known) {
                Some(why) => {
                    let message = format!("an agent may not call this command ({}: {})", why.code, why.detail);
                    Some(Envelope::failed(id, ErrorCode::PolicyRefused, &message, None))
                }
                None => admit(RootsPrincipal::Agent, known, &params).err().map(|e| e.to_envelope(id)),
            },
        };
        let mut call = Call { command: command.clone(), dry_run, id: None, job: None, waiting: Vec::new(), end: None };
        if let Some(refusal) = refusal {
            return self.refuse(key, call, refusal, &replies);
        }
        let submitted = if dry_run {
            self.tracker.submit_dry_run(command, params, self.wait)
        } else {
            self.tracker.submit(command, params, self.wait)
        };
        match submitted {
            Ok(id) => {
                call.id = Some(id);
                call.waiting.push(replies);
                self.calls.insert(key, call);
                None
            }
            Err(_) => {
                let refusal = Envelope::bare(call.command.as_str(), fid_surface::Outcome::NotRun);
                self.refuse(key, call, refusal, &replies)
            }
        }
    }

    /// Ends `call` with a refusal that no bus was asked for. The client takes a final envelope only
    /// after an acceptance, so the call gets an ID of its own, as every call of a bus in this process
    /// does. It names no job, and the envelope says that nothing ran.
    fn refuse(&mut self, key: Uuid, mut call: Call, refusal: Envelope, replies: &Replies) -> Option<ReplyBody> {
        let job = self.ids.next_key();
        call.job = Some(job);
        self.keep(key, call, refusal.clone());
        let _ = replies.send(accepted(job));
        Some(envelope(refusal))
    }

    fn cancel(&mut self, req: &Request, replies: Replies) -> Option<ReplyBody> {
        let CValue::Obj(o) = &req.params else {
            return Some(error("malformed_message", "params must be an object"));
        };
        let key = str_of(o, "key").and_then(|k| Uuid::parse(k).ok());
        let job = match o.get("params") {
            Some(CValue::Obj(p)) => str_of(p, "job").and_then(|j| Uuid::parse(j).ok()),
            _ => None,
        };
        let mine = |(k, c): &(&Uuid, &mut Call)| (job.is_some() && c.job == job) || Some(**k) == key;
        let Some((_, call)) = self.calls.iter_mut().find(mine) else {
            // Also for a job that does not exist: what other sessions run is not told.
            return Some(envelope(Envelope::failed(
                "job.cancel_job@1",
                ErrorCode::PolicyRefused,
                "this session has no such job",
                None,
            )));
        };
        if let Some(id) = call.id {
            // Deferred until the bus accepts the call; a failed send leaves it running, and its end is
            // reported all the same.
            let _ = self.tracker.request_cancel(id);
        }
        Worker::wait(call, replies)
    }

    /// Reports what the bus said since the last time.
    fn pump(&mut self) {
        struct Progress(Vec<(InvocationId, ProgressUpdate)>);
        impl ProgressSubscriber for Progress {
            fn progress(&mut self, id: InvocationId, update: &ProgressUpdate) {
                self.0.push((id, update.clone()));
            }
        }
        let mut progress = Progress(Vec::new());
        self.listen(&mut progress);
        let running: Vec<Uuid> = self.calls.iter().filter(|(_, c)| c.id.is_some()).map(|(k, _)| *k).collect();
        for key in running {
            let Some(call) = self.calls.get_mut(&key) else { continue };
            let Some(id) = call.id else { continue };
            let job = self.tracker.evidence(id).and_then(|e| e.job);
            if let (None, Some(job)) = (call.job, job) {
                call.job = Some(job);
                call.waiting.retain(|w| w.send(accepted(job)).is_ok());
            }
            for (_, update) in progress.0.iter().filter(|(of, _)| *of == id) {
                let event = object(&[
                    ("fraction", CValue::Num(update.fraction)),
                    ("kind", text("progress")),
                    ("stage", text(&update.stage)),
                ]);
                call.waiting.retain(|w| w.send(ReplyBody::Event(event.clone())).is_ok());
            }
            if !matches!(self.tracker.state(id), Some(State::Finished(_)) | None) {
                continue;
            }
            let end = match self.tracker.take(id) {
                Some(report) => report.envelope,
                None => Envelope::bare(call.command.as_str(), fid_surface::Outcome::NoReply),
            };
            for w in call.waiting.drain(..) {
                let _ = w.send(envelope(end.clone()));
            }
            if let Some(mut call) = self.calls.remove(&key) {
                call.id = None;
                self.keep(key, call, end);
            }
        }
    }

    /// Remembers that `call` ended with `end`, and forgets the envelope of the oldest one.
    fn keep(&mut self, key: Uuid, mut call: Call, end: Envelope) {
        call.end = Some(end);
        self.calls.insert(key, call);
        self.kept.push_back(key);
        while self.kept.len() > MAX_KEPT {
            let oldest = self.kept.pop_front();
            if let Some(call) = oldest.and_then(|k| self.calls.get_mut(&k)) {
                call.end = None;
            }
        }
    }

    fn list_commands(&mut self) -> ReplyBody {
        let projection = Arc::clone(&self.projection);
        let session = &mut self.tracker.transport_mut().0;
        let rows = projection.commands.iter().map(|c| {
            let reason = never(c).or_else(|| session.blocked(&c.command_id));
            object(&[
                ("command", text(c.command_id.as_str())),
                ("enabled", CValue::Bool(reason.is_none())),
                (
                    "reason",
                    reason.map_or(CValue::Null, |r| object(&[("code", text(&r.code)), ("detail", text(&r.detail))])),
                ),
            ])
        });
        ReplyBody::Event(object(&[("commands", CValue::Arr(rows.collect())), ("kind", text("commands"))]))
    }

    fn list_jobs(&self) -> ReplyBody {
        let rows = self.calls.iter().filter_map(|(key, call)| {
            let job = call.job?;
            let state = match &call.end {
                _ if call.id.is_some() => "running",
                Some(end) => end.outcome.as_str(),
                None => "ended",
            };
            Some(object(&[
                ("command", text(call.command.as_str())),
                ("dry_run", CValue::Bool(call.dry_run)),
                ("job", text(&job.to_string())),
                ("key", text(&key.to_string())),
                ("state", text(state)),
            ]))
        });
        ReplyBody::Event(object(&[("jobs", CValue::Arr(rows.collect())), ("kind", text("jobs"))]))
    }
}
