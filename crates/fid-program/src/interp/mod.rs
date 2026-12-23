//! Running Command Programs (spec node `AUTO.PROG.INTERP`). Modules land one spec leaf at a time.
//!
//! - [`engine`] (`AUTO.PROG.INTERP.ENGINE`): [`Interpreter::start`] and the [`RunHandle`] that
//!   walks a checked program, with step hooks, limits, cancellation and the event stream.
//! - [`call`] (`AUTO.PROG.INTERP.CALL`): one `invoke` step as one bus invocation through the
//!   [`StepBus`] port, and what its reply means for the run.
//! - [`links`]: recorded element IDs that a new run replaces with its own (D-080).
//! - [`operator`] (`AUTO.PROG.INTERP.OPIN`): operator steps: waiting, one validated answer, its
//!   run-input record and replay from recorded answers.
//! - [`value`]: JSON documents to typed expression values and back.

pub mod call;
pub mod engine;
pub mod links;
pub mod operator;
pub mod value;

pub use call::{idempotency_key, Invocation, StepBus, StepOutcome, StepReply, Stop, TrackedBus};
pub use engine::{
    HookDecision, Interpreter, Ports, RunArgs, RunEnd, RunEvent, RunHandle, RunState, StartError, StepHook, StepInfo,
    StepKey, Variable,
};
pub use operator::{OperatorInputError, RunInput, RunJournal};
