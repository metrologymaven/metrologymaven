//! Record to program and the release lifecycle of Command Programs and scripts (spec node
//! `AUTO.REC`). Modules land one spec leaf at a time; see `spec/auto/rec/`.
//!
//! - [`adopt`]: the agent-provenance gate on release (`AUTO.REC.ADOPT`, CONSTITUTION C5).
//! - [`life`]: lifecycle states and content identity of programs and scripts
//!   (`AUTO.REC.LIFE`).
//! - [`draft`], [`conv`], [`lift`]: the commands that write drafts: a journal range as a draft
//!   (`AUTO.REC.CONV`), a program file as a draft (D-080), recorded files as program parameters
//!   (`AUTO.REC.LIFT.PASS`).
//! - [`record`]: start, pause, resume and stop a recording (`AUTO.REC.MACRO`), and [`values`]: a
//!   recorded literal as a program parameter (`AUTO.REC.LIFT.VALUES`).
//! - [`edit`]: the edits of a draft and the editor views (`AUTO.PROG.EDIT`).
//! - [`state`]: all of it folded from the committed journal, and [`bus`]: the bus handlers of
//!   every command above and of `program.check@1`.

pub mod adopt;
pub mod bus;
pub mod conv;
pub mod draft;
pub mod edit;
pub mod life;
pub mod lift;
pub mod record;
pub mod state;
pub mod values;
