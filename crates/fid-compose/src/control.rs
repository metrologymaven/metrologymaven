//! The call that a port runs, as other threads see it: they may ask it to stop, and hear how far it is
//! (`AUTO.MCP.SESS`, `AUTO.RUN.PLAY.STATE`).
//!
//! A call is often one command of the bus, but a program is many, and between its steps it writes down how
//! they ended. So nobody cancels "the command that runs just now": that could be the one that writes that
//! down, and the record would be wrong. There is one flag for the whole call ([`CallControl::or`]), and whoever
//! carries the call out decides what may be stopped by it.

use fid_bus_api::CancelFlag;
use fid_mcp::modes::worker::{Report, RunningCall};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[derive(Default)]
struct State {
    /// A call is under way.
    runs: bool,
    report: Option<Arc<Report>>,
}

/// A handle on the call that a port runs. Every clone is the same handle.
#[derive(Clone, Default)]
pub struct CallControl {
    state: Arc<Mutex<State>>,
    /// Somebody asked the call that runs to stop.
    asked: Arc<AtomicBool>,
}

impl fmt::Debug for CallControl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let runs = self.lock().runs;
        f.debug_struct("CallControl").field("runs", &runs).field("cancelled", &self.is_cancelled()).finish()
    }
}

impl CallControl {
    /// The state holds whole values only, so that of a thread that panicked is still good.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether somebody asked this call to stop. It stays so until the call ends.
    pub fn is_cancelled(&self) -> bool {
        self.asked.load(Ordering::Acquire)
    }

    /// Asks the call that runs to stop. Returns whether there is one.
    pub fn cancel(&self) -> bool {
        let state = self.lock();
        if state.runs {
            self.asked.store(true, Ordering::Release);
        }
        state.runs
    }

    /// A flag that is set when this call is asked to stop or `other` is set. It takes no lock.
    pub(crate) fn or(&self, other: Arc<dyn CancelFlag>) -> Arc<dyn CancelFlag> {
        Arc::new(Either(Arc::clone(&self.asked), other))
    }

    /// Says that a call begins, until the answer is dropped, unless whoever sent it has said so before.
    pub(crate) fn enter(&self) -> Option<Entered> {
        if self.lock().runs {
            return None;
        }
        self.set(true);
        Some(Entered(self.clone()))
    }

    fn set(&self, runs: bool) {
        let mut state = self.lock();
        state.runs = runs;
        self.asked.store(false, Ordering::Release);
    }

    /// Says how far the call is: `fraction` from 0 to 1, and what it does.
    pub fn report(&self, fraction: f64, stage: &str) {
        let report = self.lock().report.clone();
        if let Some(report) = report.filter(|_| fraction.is_finite()) {
            report(fraction.clamp(0.0, 1.0), stage);
        }
    }
}

/// See [`CallControl::enter`].
pub(crate) struct Entered(CallControl);

impl Drop for Entered {
    fn drop(&mut self) {
        self.0.set(false);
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
        self.set(true);
    }

    fn end(&self) {
        self.set(false);
    }

    fn cancel(&self) -> bool {
        CallControl::cancel(self)
    }

    fn set_report(&self, report: Box<Report>) {
        self.lock().report = Some(Arc::from(report));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_wish_to_stop_belongs_to_one_call() {
        let control = CallControl::default();
        assert!(!control.cancel() && !control.is_cancelled(), "nothing runs");
        control.begin();
        let flag = control.or(Arc::new(AtomicBool::new(false)));
        assert!(control.enter().is_none(), "whoever sent it has said so");
        assert!(!flag.is_cancelled());
        assert!(control.cancel() && control.cancel() && control.is_cancelled() && flag.is_cancelled());
        control.end();
        // A call that nobody announced says so itself.
        let entered = control.enter().unwrap();
        assert!(!control.is_cancelled(), "the next call is another one");
        assert!(control.cancel() && control.is_cancelled());
        drop(entered);
        assert!(!control.cancel() && !control.is_cancelled());
        assert!(control.or(Arc::new(AtomicBool::new(true))).is_cancelled(), "or the caller's own");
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
