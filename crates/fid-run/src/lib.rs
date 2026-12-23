//! Runs of Command Programs (spec node `AUTO.RUN`). Modules land one spec leaf at a time; see
//! `spec/auto/run/`.
//!
//! This crate holds `AUTO.RUN.BIND` (run binding validation and run records),
//! `AUTO.RUN.EXEC.BRANCH` (the run's branch and Run entity) and `AUTO.RUN.EXEC.RETGT` (the
//! step-gate hook and the not-re-targetable step guard).
//!
//! - [`prepare_run`] (module [`prepare`]): lifecycle and principal rules, the binding check,
//!   input digests, and the [`RunPlan`] with its [`RunRecord`] (REQ-AUTO.RUN.BIND-001..005).
//! - [`record`]: the run record, its canonical JSON, its strict reader and its JSON Schema.
//! - [`ledger`]: the `RunStarted` event `AUTO.RUN.EXEC` commits and the origin-bound fold of
//!   run records (REQ-CORE.RPL.RECON.FOLD-008).
//! - [`exec::branch`]: [`open_run_target`] forks `run/<run_id>` from the principal's working
//!   branch and writes the Run entity as its first entry; the [`RunTarget`] routes the run's
//!   commits there only (`wrong_branch`); [`finalise`] writes the outcome once
//!   (`already_final`).
//! - [`exec::retarget`]: the [`StepGate`] pre-step hook and the [`RetargetGuard`], which
//!   returns `Stop(not_retargetable)` before a step marked `retargetable: false` when any
//!   bound input differs from its recorded default.
//!
//! - [`exec::cmd`]: [`execute_run`], the run from its opened target to its written outcome.
//! - [`bus`]: `program.run@1` and `project.finalise_run@1`, the first and last entry of a run's
//!   branch; the process that runs a program (`fid-compose`) issues them around [`execute_run`].
//!
//! - [`play`]: operator answers, pause and cancel, and the operator's list of programs
//!   (`AUTO.RUN.PLAY`).
//! - [`batch`]: one program over many bindings (`AUTO.RUN.BATCH`), issued in the same way.
//!
//! Nothing here panics, uses floating point in a
//! decision, or converts a unit.

pub mod batch;
pub mod bus;
pub mod exec;
pub mod ledger;
pub mod play;
pub mod prepare;
pub mod recalc;
pub mod record;
pub mod steps;
pub mod table;
pub use table::{bindings_from_table, results_table, take_serials, CellError, ResultRow, Table};

pub use exec::branch::{
    finalise, open_run_target, step_allowed, ExecError, FinalOutcome, RunBus, RunTarget, SetupCause, SetupStage,
    UnrecordedFile, CREATE_BRANCH_COMMAND, CREATE_RUN_COMMAND, FINALISE_RUN_COMMAND,
};
pub use exec::cmd::{
    execute_run, Progress, RunCtx, RunHost, RunOutcome, HUMAN_REQUIRED, MOTION_UNAVAILABLE, OPERATOR_UNAVAILABLE,
};
pub use exec::retarget::{
    GateDecision, NotRetargetable, RetargetGuard, StepGate, StepInfo, StepKey, StepResult, NOT_RETARGETABLE,
};
pub use ledger::{run_started, Applied, RunEntry, RunLedger, RUN_COMMAND, RUN_STARTED};
pub use play::live::{BatchPlace, Live};
pub use play::said::Said;
pub use prepare::{
    decided_lifecycle, prepare_run, sha256_stream, BindCtx, BindingSource, InputSource, ProgramRef, RunError, RunFlags,
    RunIds, RunPlan,
};
pub use record::{
    record_schema, run_branch, run_params, run_stage, InputDigest, NamesBefore, Note, Outcome, RecordError, RunRecord,
    SameFile, RECORD_KEYS, RECORD_SCHEMA,
};
