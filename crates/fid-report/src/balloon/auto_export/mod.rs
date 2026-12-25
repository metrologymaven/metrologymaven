//! A drawing with its balloons and the rows of its Form 3 (`RPT.BALLOON.AUTO.EXPORT`).
//!
//! [`pack`] makes the customer's PDF with the balloons as vectors over it, and one row for each
//! balloon. The command [`EXPORT_BALLOON_PACK`], which writes both into an export root, runs in
//! `fid-report-out`, where the exports are; its definition is here, as the other commands of balloons.

mod defs;
mod draw;
mod pack;
mod require;

pub use defs::command_defs;
pub use draw::ballooned_pdf;
pub use pack::{pack, Form3Result, Form3Row, Pack, PackError, PackOptions, PackSources};
pub use require::{Requirement, COUNT_ATTRIBUTE};

/// The command and its journal event.
pub const EXPORT_BALLOON_PACK: &str = "report.export_balloon_pack@1";
