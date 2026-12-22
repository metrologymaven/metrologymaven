//! Which screen is shown and which touches count (spec nodes `VIZ.KIOSK.STEPS.LOCK` and
//! `VIZ.KIOSK.CYCLE.ESCAL`).
//!
//! [`Kiosk`] is fed by what happens to the run and answers two questions: what is on the screen
//! ([`Kiosk::screen`]) and what may be touched ([`Kiosk::controls`]). The host sends nothing it did
//! not get past [`Kiosk::admit`]. After an accepted answer the screen says that the program works
//! until the run asks again, so the next step is never shown early (REQ-VIZ.KIOSK.STEPS.LOCK-002).
//!
//! **Failures.** The program format has no operator decisions for a failed step, so every failure
//! blocks the kiosk until a supervisor decides. The block outlives the process: the host keeps
//! [`Escalation`] and starts again with [`Kiosk::blocked`]. Who a supervisor is, and proving it, is
//! the bus's and the host's business; [`Kiosk::resolve`] only moves the screen on.

use crate::form::Form;
use fid_canon::CValue;
use fid_program::interp::StepKey;
use fid_program::{OperatorDescriptor, Uuid7};
use std::fmt;

/// What is on the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Screen {
    /// The programs of the station and the serial.
    Choose,
    /// The program runs, or the answer was accepted and it has not asked again.
    Working,
    /// The step the run waits at, with [`Kiosk::form`].
    Step(StepKey),
    Paused,
    /// The run failed; a supervisor decides.
    Blocked,
    /// The run ended, with its summary.
    Done,
}

/// What a touch asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Touch {
    /// Start the chosen program.
    Start,
    /// Send the answer of this step.
    Answer(StepKey),
    Pause,
    Resume,
    /// Cancel the kiosk's own run.
    Cancel,
    CallSupervisor,
    /// Back to the programs, for the next part.
    NextPart,
}

/// The screen does not offer the touch. Nothing was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotInStep;

impl fmt::Display for NotInStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not_in_step")
    }
}

impl std::error::Error for NotInStep {}

/// How a run ended, as far as the screen cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Succeeded,
    Cancelled,
    Failed,
}

/// A failure that waits for a supervisor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Escalation {
    pub run: Uuid7,
    /// The step that failed; `None` when the run failed before a step or at its end.
    pub step: Option<StepKey>,
    /// The run's stop code.
    pub code: String,
}

impl Escalation {
    /// `{"code", "run", "step": {"iteration_path", "step_id"} | null}`.
    pub fn to_value(&self) -> CValue {
        let pairs = [
            ("code", CValue::Str(self.code.clone())),
            ("run", CValue::Str(self.run.to_string())),
            ("step", self.step.as_ref().map_or(CValue::Null, StepKey::to_value)),
        ];
        CValue::Obj(pairs.map(|(k, v)| (k.to_owned(), v)).into())
    }

    /// Reads [`Escalation::to_value`] strictly.
    pub fn from_value(v: &CValue) -> Option<Escalation> {
        let CValue::Obj(o) = v else { return None };
        let (3, Some(CValue::Str(code)), Some(CValue::Str(run)), Some(step)) =
            (o.len(), o.get("code"), o.get("run"), o.get("step"))
        else {
            return None;
        };
        let step = match step {
            CValue::Null => None,
            CValue::Obj(s) => {
                let (2, Some(CValue::Str(id)), Some(CValue::Arr(path))) =
                    (s.len(), s.get("step_id"), s.get("iteration_path"))
                else {
                    return None;
                };
                let number = |n: &CValue| match n {
                    CValue::Num(n) if n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(n) => Some(*n as u32),
                    _ => None,
                };
                let iteration_path = path.iter().map(number).collect::<Option<_>>()?;
                Some(StepKey { step_id: Uuid7::parse(id)?, iteration_path })
            }
            _ => return None,
        };
        Some(Escalation { run: Uuid7::parse(run)?, step, code: code.clone() })
    }
}

/// What a supervisor decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    /// The same program, variant and serial again, as a new run.
    RestartCycle,
    AbandonCycle,
}

/// The state behind the screen (module docs).
#[derive(Debug, Clone)]
pub struct Kiosk {
    screen: Screen,
    paused: bool,
    form: Option<Form>,
    escalation: Option<Escalation>,
}

impl Default for Kiosk {
    fn default() -> Kiosk {
        Kiosk { screen: Screen::Choose, paused: false, form: None, escalation: None }
    }
}

impl Kiosk {
    /// At the program chooser.
    pub fn new() -> Kiosk {
        Kiosk::default()
    }

    /// After a restart of the process with an open failure.
    pub fn blocked(e: Escalation) -> Kiosk {
        Kiosk { screen: Screen::Blocked, escalation: Some(e), ..Kiosk::default() }
    }

    pub fn screen(&self) -> Screen {
        if self.paused && matches!(self.screen, Screen::Working | Screen::Step(_)) {
            Screen::Paused
        } else {
            self.screen.clone()
        }
    }

    /// The form of the step on the screen.
    pub fn form(&mut self) -> Option<&mut Form> {
        match self.screen() {
            Screen::Step(_) => self.form.as_mut(),
            _ => None,
        }
    }

    /// The open failure.
    pub fn escalation(&self) -> Option<&Escalation> {
        self.escalation.as_ref()
    }

    /// Everything that may be touched now.
    pub fn controls(&self) -> Vec<Touch> {
        match self.screen() {
            Screen::Choose => vec![Touch::Start],
            Screen::Working => vec![Touch::Pause, Touch::Cancel],
            Screen::Step(key) => vec![Touch::Answer(key), Touch::Pause, Touch::Cancel],
            Screen::Paused => vec![Touch::Resume, Touch::Cancel],
            Screen::Blocked => vec![Touch::CallSupervisor],
            Screen::Done => vec![Touch::NextPart],
        }
    }

    /// The allow-list: whether the host may act on `touch` now.
    pub fn admit(&self, touch: &Touch) -> Result<(), NotInStep> {
        if self.controls().contains(touch) {
            Ok(())
        } else {
            Err(NotInStep)
        }
    }

    /// The run was started.
    pub fn started(&mut self) {
        *self = Kiosk { screen: Screen::Working, ..Kiosk::default() };
    }

    /// The run waits at `key`. Asked again at the same step, the form keeps what was typed.
    pub fn asked(&mut self, key: &StepKey, descriptor: &OperatorDescriptor) {
        if self.screen != Screen::Step(key.clone()) {
            self.form = Some(Form::new(descriptor));
            self.screen = Screen::Step(key.clone());
        }
    }

    /// The answer of the step on the screen was accepted.
    pub fn accepted(&mut self) {
        if matches!(self.screen, Screen::Step(_)) {
            (self.screen, self.form) = (Screen::Working, None);
        }
    }

    /// The run was paused or resumed.
    pub fn paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// The run ended; `failure` says where and why a failed one did.
    pub fn ended(&mut self, end: End, failure: Option<Escalation>) {
        (self.form, self.paused) = (None, false);
        match end {
            End::Succeeded | End::Cancelled => self.screen = Screen::Done,
            End::Failed => (self.screen, self.escalation) = (Screen::Blocked, failure),
        }
    }

    /// A supervisor decided, and the decision is journaled. Returns whether the host starts the
    /// cycle again; `None` if nothing was blocked.
    pub fn resolve(&mut self, r: Resolution) -> Option<bool> {
        if self.screen != Screen::Blocked {
            return None;
        }
        *self = Kiosk::default();
        Some(r == Resolution::RestartCycle)
    }

    /// Back to the chooser after an ended run. `false` if the run has not ended.
    pub fn next_part(&mut self) -> bool {
        let done = self.screen == Screen::Done;
        if done {
            *self = Kiosk::default();
        }
        done
    }
}
