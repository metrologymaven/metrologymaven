//! Pause, resume and cancel a run from another thread than the one that runs it (the pause of spec
//! node `AUTO.RUN.PLAY.STATE`).
//!
//! A [`RunControl`] is a handle anyone in the process may clone: the button of a kiosk, a signal
//! handler. A pause takes effect at the next step boundary, through the gate chain: the step that
//! runs is finished first, and the run then waits until it is resumed or cancelled. Nothing here
//! can let a step run that another gate holds back.

use crate::exec::retarget::{GateDecision, StepGate, StepInfo, StepKey};
use fid_bus::handler::{CancelSource, CancelToken};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The reason a paused run gives for its hold.
pub const PAUSED: &str = "paused";

#[derive(Default)]
struct Shared {
    paused: AtomicBool,
    cancel: CancelSource,
}

/// The handle (module docs).
#[derive(Clone, Default)]
pub struct RunControl(Arc<Shared>);

impl RunControl {
    pub fn new() -> RunControl {
        RunControl::default()
    }

    /// Holds the run before its next step. `false` if it was paused already.
    pub fn pause(&self) -> bool {
        !self.0.paused.swap(true, Ordering::SeqCst)
    }

    /// Lets a paused run go on. `false` if it was not paused.
    pub fn resume(&self) -> bool {
        self.0.paused.swap(false, Ordering::SeqCst)
    }

    pub fn is_paused(&self) -> bool {
        self.0.paused.load(Ordering::SeqCst)
    }

    /// Ends the run as `cancelled` at the next step boundary, also while it is paused or waits for
    /// an operator. It cannot be taken back.
    pub fn cancel(&self) {
        self.0.cancel.cancel();
    }

    /// The token of [`RunControl::cancel`].
    pub fn token(&self) -> CancelToken {
        self.0.cancel.token()
    }

    /// The gate of [`RunControl::pause`].
    pub fn gate(&self) -> Box<dyn StepGate> {
        Box::new(PauseGate(self.clone()))
    }
}

struct PauseGate(RunControl);

impl StepGate for PauseGate {
    fn before_step(&self, _: &StepKey, _: &StepInfo) -> GateDecision {
        if self.0.is_paused() {
            GateDecision::Hold(PAUSED.to_owned())
        } else {
            GateDecision::Allow
        }
    }
}
