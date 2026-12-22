//! The bus of the open project on a thread of its own, so that a long command does not stop the
//! window (D-068). Every call goes through the one thread, in order.
//!
//! [`WorkerPort`] answers a call as any port does. When the session has asked with
//! [`Worker::later`], the next call gets a ticket at once and its reply comes with
//! [`Worker::done`]. A ticket is a [`ApiReply::RequestFiled`] that only [`Worker::ticket`] reads.
use crate::session::lock;
use fid_bus_api::{ApiError, ApiReply, ApiStage, BusCall, BusPort, CancelFlag, ChannelInfo, PrincipalKind};
use fid_compose::{CallCanceller, HostPort};
use fid_surface::Envelope;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

const TICKET: &str = "fid-desktop-ticket-";

enum Order {
    Now(BusCall, Arc<dyn CancelFlag>, Sender<ApiReply>),
    Later(u64, BusCall, Arc<dyn CancelFlag>),
    Confirm(Sender<(Result<(), ApiError>, PrincipalKind)>),
}

type Wake = Box<dyn Fn() + Send>;

#[derive(Default)]
struct Shared {
    later: AtomicBool,
    /// The session is gone: what has not begun does not begin.
    closing: AtomicBool,
    next: AtomicU64,
    /// The ticket of the call that runs, held while a call is cancelled, so that a cancel never
    /// meets the call after it.
    running: Mutex<Option<u64>>,
    /// Tickets cancelled before their call began.
    dropped: Mutex<Vec<u64>>,
    done: Mutex<VecDeque<(u64, ApiReply)>>,
    wake: Mutex<Option<Wake>>,
    canceller: CallCanceller,
}

/// The session's side of the thread.
#[derive(Clone)]
pub(crate) struct Worker(Arc<Shared>);

impl Worker {
    /// Whether the next call gets a ticket.
    pub fn later(&self, on: bool) {
        self.0.later.store(on, Ordering::Release);
    }
    /// The ticket in the reply of a call that has not run yet.
    pub fn ticket(reply: &Envelope) -> Option<u64> {
        reply.request_id.as_deref()?.strip_prefix(TICKET)?.parse().ok()
    }
    /// Called on the worker's thread when a reply waits in [`Worker::done`].
    pub fn on_done(&self, wake: Wake) {
        *lock(&self.0.wake) = Some(wake);
    }
    pub fn done(&self) -> Option<(u64, ApiReply)> {
        lock(&self.0.done).pop_front()
    }
    /// Asks a call to stop. What it has committed stays.
    pub fn cancel(&self, ticket: u64) {
        let running = lock(&self.0.running);
        if *running == Some(ticket) {
            self.0.canceller.cancel();
        } else {
            lock(&self.0.dropped).push(ticket);
        }
    }
}

/// The port of a project, called on its own thread.
pub(crate) struct WorkerPort {
    orders: Option<Sender<Order>>,
    thread: Option<JoinHandle<()>>,
    shared: Arc<Shared>,
    channel: ChannelInfo,
    principal: PrincipalKind,
    /// The answer when the thread has ended.
    gone: ApiError,
}

impl WorkerPort {
    pub fn start(port: HostPort) -> std::io::Result<(Self, Worker)> {
        let error = |code, reason, detail| {
            ApiError::new(code, reason, detail, ApiStage::Session).map_err(|e| std::io::Error::other(e.to_string()))
        };
        let gone = error("internal", "invariant", "the thread of the project has ended")?;
        let stopped = error("cancelled", "requested", "cancelled before it began")?;
        let fault = error("internal", "invariant", "the command ended with a fault; the project is read again")?;
        let answers = [stopped, fault];
        let shared = Arc::new(Shared { canceller: port.canceller(), ..Shared::default() });
        let (channel_info, principal) = (port.channel(), port.principal_kind());
        let (orders, inbox) = channel();
        let of_thread = Arc::clone(&shared);
        let thread =
            std::thread::Builder::new().name("bus".into()).spawn(move || work(port, &inbox, &of_thread, &answers))?;
        let worker = Worker(Arc::clone(&shared));
        Ok((
            Self { orders: Some(orders), thread: Some(thread), shared, channel: channel_info, principal, gone },
            worker,
        ))
    }

    fn send(&self, order: Order) -> bool {
        self.orders.as_ref().is_some_and(|o| o.send(order).is_ok())
    }
}

/// Runs a call. A fault in a command is an answer too: without it the window would wait for ever.
fn run(call: impl FnOnce() -> ApiReply, fault: &ApiError) -> ApiReply {
    let run = std::panic::AssertUnwindSafe(call);
    std::panic::catch_unwind(run).unwrap_or_else(|_| ApiReply::Failed(fault.clone()))
}

fn work(mut port: HostPort, inbox: &Receiver<Order>, shared: &Shared, [stopped, fault]: &[ApiError; 2]) {
    while let Ok(order) = inbox.recv() {
        match order {
            Order::Now(call, cancel, reply) => {
                let _ = reply.send(run(|| port.call_cancellable(&call, cancel), fault));
            }
            Order::Confirm(reply) => {
                let done = port.confirm_human();
                let _ = reply.send((done, port.principal_kind()));
            }
            Order::Later(ticket, call, cancel) => {
                *lock(&shared.running) = Some(ticket);
                let dropped = shared.closing.load(Ordering::Acquire) || lock(&shared.dropped).contains(&ticket);
                let reply = if dropped {
                    ApiReply::Failed(stopped.clone())
                } else {
                    run(|| port.call_cancellable(&call, cancel), fault)
                };
                *lock(&shared.running) = None;
                lock(&shared.dropped).retain(|t| *t != ticket);
                lock(&shared.done).push_back((ticket, reply));
                if let Some(wake) = lock(&shared.wake).as_ref() {
                    wake();
                }
            }
        }
    }
}

impl BusPort for WorkerPort {
    fn channel(&self) -> ChannelInfo {
        self.channel.clone()
    }
    fn principal_kind(&self) -> PrincipalKind {
        self.principal
    }
    fn confirm_human(&mut self) -> Result<(), ApiError> {
        let (reply, answer) = channel();
        self.send(Order::Confirm(reply));
        match answer.recv() {
            Ok((done, principal)) => {
                self.principal = principal;
                done
            }
            Err(_) => Err(self.gone.clone()),
        }
    }
    fn call_cancellable(&mut self, call: &BusCall, cancel: Arc<dyn CancelFlag>) -> ApiReply {
        if self.shared.later.swap(false, Ordering::AcqRel) {
            let ticket = self.shared.next.fetch_add(1, Ordering::Relaxed);
            if self.send(Order::Later(ticket, call.clone(), Arc::clone(&cancel))) {
                return ApiReply::RequestFiled { request_id: format!("{TICKET}{ticket}") };
            }
        }
        let (reply, answer) = channel();
        self.send(Order::Now(call.clone(), cancel, reply));
        answer.recv().unwrap_or_else(|_| ApiReply::Failed(self.gone.clone()))
    }
}

impl Drop for WorkerPort {
    /// Ends the thread and releases the project. A command that still runs is asked to stop.
    fn drop(&mut self) {
        self.shared.closing.store(true, Ordering::Release);
        self.orders = None;
        if let Some(thread) = self.thread.take() {
            // A call that is just about to begin misses a single request.
            while !thread.is_finished() {
                self.shared.canceller.cancel();
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_command_that_panics_is_answered() {
        let fault = ApiError::new("internal", "invariant", "a fault", ApiStage::Session).unwrap();
        let ApiReply::Failed(e) = run(|| panic!("the panic of this test"), &fault) else { panic!("no fault") };
        assert_eq!((e.code(), e.detail()), ("internal", "a fault"));
    }
}
