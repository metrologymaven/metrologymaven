//! The call that a port runs, as other threads see it: they may ask it to stop, and hear how far it is
//! (`AUTO.MCP.SESS`, `AUTO.RUN.PLAY.STATE`).
//!
//! A call is often one command of the bus, but a program is many. So the wish to stop is kept here for the
//! whole call and handed to the command of the bus that runs just now, if one does.

use fid_bus::port::CallCanceller;
use fid_bus_api::CancelFlag;
use fid_mcp::modes::worker::{Report, RunningCall};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

type Hook = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct State {
    /// A call is under way.
    runs: bool,
    hooks: Vec<Hook>,
    report: Option<Arc<Report>>,
}

/// A handle on the call that a port runs. Every clone is the same handle.
#[derive(Clone, Default)]
pub struct CallControl {
    state: Arc<Mutex<State>>,
    /// Somebody asked the call that runs to stop.
    asked: Arc<AtomicBool>,
    bus: CallCanceller,
}

impl fmt::Debug for CallControl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.lock();
        f.debug_struct("CallControl").field("runs", &state.runs).field("cancelled", &self.is_cancelled()).finish()
    }
}

impl CallControl {
    /// The control of the port whose commands `bus` cancels.
    pub fn new(bus: CallCanceller) -> CallControl {
        CallControl { bus, ..CallControl::default() }
    }

    /// The state holds whole values only, so that of a thread that panicked is still good.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether somebody asked this call to stop. It stays so until the call ends.
    pub fn is_cancelled(&self) -> bool {
        self.asked.load(Ordering::Acquire)
    }

    /// A flag that is set when this call is asked to stop or `other` is set. It takes no lock.
    pub(crate) fn or(&self, other: Arc<dyn CancelFlag>) -> Arc<dyn CancelFlag> {
        Arc::new(Either(Arc::clone(&self.asked), other))
    }

    /// Has `hook` called when the call is asked to stop, on the thread that asks; at once if it was already.
    /// Nobody can ask a call that no [`RunningCall::begin`] announced, as on the command line.
    pub fn on_cancel(&self, hook: impl Fn() + Send + Sync + 'static) {
        let mut state = self.lock();
        if self.is_cancelled() {
            drop(state);
            hook();
        } else if state.runs {
            state.hooks.push(Arc::new(hook));
        }
    }

    /// Says how far the call is: `fraction` from 0 to 1, and what it does.
    pub fn report(&self, fraction: f64, stage: &str) {
        let report = self.lock().report.clone();
        if let Some(report) = report.filter(|_| fraction.is_finite()) {
            report(fraction.clamp(0.0, 1.0), stage);
        }
    }
}

struct Either(Arc<AtomicBool>, Arc<dyn CancelFlag>);

impl CancelFlag for Either {
    fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire) || self.1.is_cancelled()
    }
}

impl RunningCall for CallControl {
    fn begin(&self) {
        let mut state = self.lock();
        state.runs = true;
        self.asked.store(false, Ordering::Release);
        state.hooks.clear();
        self.bus.arm();
    }

    fn end(&self) {
        let mut state = self.lock();
        state.runs = false;
        self.asked.store(false, Ordering::Release);
        state.hooks.clear();
        self.bus.disarm();
    }

    fn cancel(&self) -> bool {
        let hooks = {
            let mut state = self.lock();
            if !state.runs {
                return false;
            }
            self.asked.store(true, Ordering::Release);
            std::mem::take(&mut state.hooks)
        };
        self.bus.cancel();
        hooks.iter().for_each(|hook| hook());
        true
    }

    fn set_report(&self, report: Box<Report>) {
        self.lock().report = Some(Arc::from(report));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn a_wish_to_stop_belongs_to_one_call() {
        let control = CallControl::default();
        assert!(!control.cancel(), "nothing runs");
        control.begin();
        let told = Arc::new(AtomicUsize::new(0));
        let hook = |told: &Arc<AtomicUsize>| {
            let told = Arc::clone(told);
            move || {
                told.fetch_add(1, Ordering::SeqCst);
            }
        };
        control.on_cancel(hook(&told));
        assert!(control.cancel() && control.cancel() && control.is_cancelled());
        assert_eq!(told.load(Ordering::SeqCst), 1, "each hook once");
        control.on_cancel(hook(&told));
        assert_eq!(told.load(Ordering::SeqCst), 2, "at once when it comes late");
        control.end();
        control.begin();
        assert!(!control.is_cancelled(), "the next call is another one");
    }

    #[test]
    fn a_report_is_a_fraction() {
        let control = CallControl::default();
        control.report(0.5, "nobody listens");
        let said = Arc::new(Mutex::new(Vec::new()));
        let to = Arc::clone(&said);
        control.set_report(Box::new(move |f, s| to.lock().unwrap().push((f, s.to_owned()))));
        control.report(2.0, "a");
        control.report(f64::NAN, "b");
        assert_eq!(*said.lock().unwrap(), [(1.0, "a".to_owned())]);
    }
}
