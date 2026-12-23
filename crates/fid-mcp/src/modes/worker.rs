//! A bus on a thread of its own (REQ-AUTO.MCP.SESS-011, -012; D-070 point 7).
//!
//! The bus in this process runs most commands inside the send, which returns when they are over.
//! Behind a [`WorkerTransport`] the session goes on reading and answering meanwhile. Commands are
//! sent one after the other, in the order in which they came. One that has not been sent can be
//! withdrawn. One inside the send is asked to stop through its [`RunningCall`]; it ends where it can,
//! and one that has begun to commit does not stop. One that the bus runs as a job of its own is
//! cancelled there.
//!
//! Dropping the transport withdraws what was not sent, asks the send that is under way to stop, waits
//! for it and then drops the bus, which releases the project and its lock.

use crate::session::{AgentPrincipal, BranchRef, McpTransport, MAX_PENDING_CALLS};
use fid_canon::CValue;
use fid_surface::jobs::{BusEvent, BusRequest, BusTransport, KeySource, Purpose, SendError, SystemKeySource, Uuid};
use fid_surface::{Envelope, Outcome};
use fid_types::{CommandId, PrincipalKind};
use std::collections::{BTreeSet, VecDeque};
use std::fmt;
use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Is told how far a call is: a fraction from 0 to 1, and what it does.
pub type Report = dyn Fn(f64, &str) + Send + Sync;

/// The command inside a send, for other threads than the one that runs it.
pub trait RunningCall: Send + Sync {
    /// The next send begins. What was asked of an earlier one is forgotten.
    fn begin(&self);
    /// The send is over.
    fn end(&self);
    /// Asks the command to stop. False if none runs.
    fn cancel(&self) -> bool;
    /// Who is told how far the command is.
    fn set_report(&self, report: Box<Report>);
}

/// Why a cancellation or a wait is refused.
const RUNNING: &str = "the command is running and cannot be interrupted";
/// How often the bus is looked at while it has a job of its own.
const LOOK: Duration = Duration::from_millis(2);

#[derive(Default)]
struct Shared {
    /// Accepted commands that were not sent, each with the job the session knows.
    queue: VecDeque<(BusRequest, Uuid)>,
    /// Requests about a job that the bus runs, with the job the session knows.
    about: VecDeque<(BusRequest, Uuid)>,
    /// The job whose command is inside the send.
    sending: Option<Uuid>,
    running: Option<Arc<dyn RunningCall>>,
    events: VecDeque<BusEvent>,
    wake: Option<Box<dyn Fn() + Send>>,
    /// The keys of the commands that the bus runs as jobs of its own.
    jobs: BTreeSet<Uuid>,
    stop: bool,
}

struct Desk {
    shared: Mutex<Shared>,
    work: Condvar,
}

impl Desk {
    /// The state holds whole values only, so that of a thread that panicked is still good.
    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn sent(&self) {
        let mut shared = self.lock();
        shared.sending = None;
        if let Some(running) = &shared.running {
            running.end();
        }
    }

    fn note_jobs(&self, open: &[Sent]) {
        self.lock().jobs = open.iter().filter(|s| s.theirs.is_some()).map(|s| s.key).collect();
    }

    fn tell(&self, events: Vec<BusEvent>) {
        if events.is_empty() {
            return;
        }
        let mut shared = self.lock();
        shared.events.extend(events);
        if let Some(wake) = &shared.wake {
            wake();
        }
    }

    /// What to send next: first what is about a job. `Next::Look` when `jobs` are running and there
    /// is nothing to send.
    fn next(&self, jobs: bool) -> Next {
        let mut shared = self.lock();
        loop {
            if let Some((request, job)) = shared.about.pop_front() {
                return Next::Send(request, job);
            }
            if shared.stop {
                return Next::Stop;
            }
            if let Some((request, job)) = shared.queue.pop_front() {
                shared.sending = Some(job);
                if let Some(running) = &shared.running {
                    running.begin();
                }
                return Next::Send(request, job);
            }
            if jobs {
                let (held, timeout) = self.work.wait_timeout(shared, LOOK).unwrap_or_else(PoisonError::into_inner);
                if timeout.timed_out() {
                    return Next::Look;
                }
                shared = held;
            } else {
                shared = self.work.wait(shared).unwrap_or_else(PoisonError::into_inner);
            }
        }
    }
}

enum Next {
    Send(BusRequest, Uuid),
    Look,
    Stop,
}

/// Runs the bus `T` on a thread.
pub struct WorkerTransport {
    desk: Arc<Desk>,
    worker: Option<JoinHandle<()>>,
    principal: PrincipalKind,
    keys: SystemKeySource,
    told_gone: bool,
}

impl fmt::Debug for WorkerTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkerTransport").field("principal", &self.principal).finish_non_exhaustive()
    }
}

impl WorkerTransport {
    pub fn new<T: McpTransport + Send + 'static>(bus: T) -> io::Result<WorkerTransport> {
        let desk = Arc::new(Desk { shared: Mutex::default(), work: Condvar::new() });
        let principal = bus.principal_kind();
        if let Some(running) = bus.running_call() {
            let about = Arc::downgrade(&desk);
            running.set_report(Box::new(move |fraction, stage| {
                let Some(desk) = about.upgrade() else { return };
                let job = desk.lock().sending;
                if let Some(job) = job {
                    desk.tell(vec![BusEvent::Progress { job, fraction, stage: stage.to_owned() }]);
                }
            }));
            desk.lock().running = Some(running);
        }
        let theirs = Arc::clone(&desk);
        let worker = thread::Builder::new().name("fid-mcp-bus".into()).spawn(move || work(bus, &theirs))?;
        Ok(WorkerTransport { desk, worker: Some(worker), principal, keys: SystemKeySource::new(), told_gone: false })
    }

    fn running(&self) -> bool {
        self.worker.as_ref().is_some_and(|w| !w.is_finished())
    }
}

/// A command that the bus has.
struct Sent {
    key: Uuid,
    command: CommandId,
    /// The job as the session knows it, and as the bus does once it has said so.
    job: Uuid,
    theirs: Option<Uuid>,
}

fn work<T: McpTransport>(mut bus: T, desk: &Desk) {
    let mut open: Vec<Sent> = Vec::new();
    loop {
        match desk.next(!open.is_empty()) {
            Next::Stop => return,
            Next::Look => bus.idle(),
            Next::Send(request, job) if request.purpose == Purpose::Submit => {
                let sent = bus.send(&request);
                desk.sent();
                match sent {
                    Ok(()) => open.push(Sent { key: request.key, command: request.command, job, theirs: None }),
                    Err(e) => {
                        let outcome = if e == SendError::NotSent { Outcome::NotRun } else { Outcome::NoReply };
                        let envelope = Box::new(Envelope::bare(request.command.as_str(), outcome));
                        desk.tell(vec![BusEvent::Finished { key: request.key, job, envelope }]);
                    }
                }
            }
            Next::Send(mut request, job) => {
                let theirs = open.iter().find(|s| s.job == job).and_then(|s| s.theirs);
                let sent = match (theirs, &mut request.params) {
                    (Some(theirs), CValue::Obj(o)) => {
                        o.insert("job".to_string(), CValue::Str(theirs.to_string()));
                        bus.send(&request).is_ok()
                    }
                    _ => false,
                };
                if !sent {
                    desk.tell(vec![refused(&request, "the bus has no such job")]);
                }
            }
        }
        let mut events = Vec::new();
        while let Some(event) = bus.recv() {
            events.extend(translate(event, &mut open));
        }
        if bus.is_disconnected() && !open.is_empty() {
            open.clear();
            events.push(BusEvent::Disconnected);
        }
        desk.note_jobs(&open);
        desk.tell(events);
    }
}

/// An event of the bus with the job the session knows. The session was told of the acceptance.
fn translate(event: BusEvent, open: &mut Vec<Sent>) -> Option<BusEvent> {
    match event {
        BusEvent::Accepted { key, job } => {
            open.iter_mut().find(|s| s.key == key)?.theirs = Some(job);
            None
        }
        BusEvent::Progress { job, fraction, stage } => {
            let job = open.iter().find(|s| s.theirs == Some(job))?.job;
            Some(BusEvent::Progress { job, fraction, stage })
        }
        BusEvent::Finished { key, envelope, .. } => {
            let at = open.iter().position(|s| s.key == key)?;
            Some(BusEvent::Finished { key, job: open.swap_remove(at).job, envelope })
        }
        BusEvent::Refused { key, attempt, reason } => match open.iter().position(|s| s.key == key) {
            // The bus did not take the command: it did not run.
            Some(at) if open.get(at).is_some_and(|s| s.theirs.is_none()) => {
                let sent = open.swap_remove(at);
                let envelope = Box::new(Envelope::bare(sent.command.as_str(), Outcome::NotRun));
                Some(BusEvent::Finished { key, job: sent.job, envelope })
            }
            Some(_) => None,
            None => Some(BusEvent::Refused { key, attempt, reason }),
        },
        BusEvent::Disconnected => {
            open.clear();
            Some(BusEvent::Disconnected)
        }
        BusEvent::Reconnected => Some(BusEvent::Reconnected),
    }
}

fn refused(request: &BusRequest, reason: &str) -> BusEvent {
    BusEvent::Refused { key: request.key, attempt: request.attempt, reason: reason.to_string() }
}

impl BusTransport for WorkerTransport {
    fn send(&mut self, request: &BusRequest) -> Result<(), SendError> {
        if !self.running() {
            return Err(SendError::NotSent);
        }
        let mut shared = self.desk.lock();
        if request.purpose == Purpose::Submit {
            if shared.queue.len() >= MAX_PENDING_CALLS {
                return Err(SendError::NotSent);
            }
            let job = self.keys.next_key();
            shared.events.push_back(BusEvent::Accepted { key: request.key, job });
            shared.queue.push_back((request.clone(), job));
            self.desk.work.notify_one();
            return Ok(());
        }
        let named = match &request.params {
            CValue::Obj(o) => match o.get("job") {
                Some(CValue::Str(job)) => Uuid::parse(job).ok(),
                _ => None,
            },
            _ => None,
        };
        let waiting = shared.queue.iter().position(|(_, job)| Some(*job) == named);
        match (named, waiting) {
            (Some(_), Some(at)) if request.purpose == Purpose::Cancel => {
                if let Some((withdrawn, job)) = shared.queue.remove(at) {
                    let envelope = Box::new(Envelope::bare(withdrawn.command.as_str(), Outcome::Cancelled));
                    shared.events.push_back(BusEvent::Finished { key: withdrawn.key, job, envelope });
                }
            }
            (Some(job), None) if shared.sending != Some(job) => {
                shared.about.push_back((request.clone(), job));
                self.desk.work.notify_one();
            }
            _ => {
                // Under the lock, under which calls begin and end: else the next call could be the one that is stopped.
                let running = shared.running.as_ref().filter(|_| request.purpose == Purpose::Cancel);
                if !running.is_some_and(|running| running.cancel()) {
                    shared.events.push_back(refused(request, RUNNING));
                }
            }
        }
        Ok(())
    }

    /// The thread ends by itself only when a command panics. Then no event comes any more, so the end of
    /// the connection is told once: whoever waits learns that it gets no reply.
    fn recv(&mut self) -> Option<BusEvent> {
        // Asked first: what the thread said before it ended is still there.
        let gone = !self.running();
        let event = self.desk.lock().events.pop_front();
        if event.is_none() && gone && !self.told_gone {
            self.told_gone = true;
            return Some(BusEvent::Disconnected);
        }
        event
    }
}

impl McpTransport for WorkerTransport {
    /// The bus in this process was opened for the agent and its branch.
    fn bind_session(&mut self, _channel: &'static str, _principal: &AgentPrincipal, _branch: &BranchRef) {}

    fn principal_kind(&self) -> PrincipalKind {
        self.principal
    }

    fn is_disconnected(&self) -> bool {
        !self.running() && self.desk.lock().events.is_empty()
    }

    fn set_waker(&mut self, wake: Box<dyn Fn() + Send>) {
        self.desk.lock().wake = Some(wake);
    }

    fn accepts_early(&self) -> bool {
        true
    }

    fn is_job(&self, key: Uuid) -> bool {
        self.desk.lock().jobs.contains(&key)
    }

    fn withdraw(&mut self, key: Uuid) -> bool {
        let mut shared = self.desk.lock();
        let before = shared.queue.len();
        shared.queue.retain(|(request, _)| request.key != key);
        shared.queue.len() < before
    }

    /// The thread only ends by itself when a command panics.
    fn failure(&self) -> Option<String> {
        (!self.running()).then(|| "the bus of this process ended unexpectedly".to_string())
    }
}

impl Drop for WorkerTransport {
    fn drop(&mut self) {
        let running = {
            let mut shared = self.desk.lock();
            shared.stop = true;
            shared.queue.clear();
            shared.running.clone()
        };
        if let Some(running) = running {
            running.cancel();
        }
        self.desk.work.notify_one();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
