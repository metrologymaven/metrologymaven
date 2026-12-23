//! Running a program with a person beside it (spec node `AUTO.RUN.PLAY`).
//!
//! - [`answer`]: `program.answer_step@1`, the journaled answer to an operator step.
//! - [`control`]: pause, resume and cancel a run from another thread.
//! - [`live`]: what a screen beside the run is told; [`said`]: a reason as a sentence.
//! - [`results`]: `program.show_results@1`, what a run measured.
//! - [`select`]: `program.list_operator_programs@1`, what an operator may run.

pub mod answer;
pub mod control;
pub mod going;
pub mod live;
pub mod results;
pub mod said;
pub mod select;
pub mod state;
