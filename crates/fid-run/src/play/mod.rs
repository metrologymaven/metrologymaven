//! Running a program with a person beside it (spec node `AUTO.RUN.PLAY`).
//!
//! - [`answer`]: `program.answer_step@1`, the journaled answer to an operator step.
//! - [`control`]: pause, resume and cancel a run from another thread.
//! - [`select`]: `program.list_operator_programs@1`, what an operator may run.

pub mod answer;
pub mod control;
pub mod select;
pub mod state;
