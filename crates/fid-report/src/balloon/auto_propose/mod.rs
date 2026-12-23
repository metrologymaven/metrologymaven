//! Proposed balloons and characteristics for a drawing (`RPT.BALLOON.AUTO.PROPOSE`).
//!
//! `report.propose_balloons@1` (`W1`) reads the text of a drawing revision, finds the callouts and
//! gives each a number, a place for its balloon and, if the callout is clear, a ready
//! characteristic. It changes no balloon and no characteristic. [`adopt`] runs
//! `report.add_char_balloon@1` for what was accepted of the list, by whoever may write (D-072).
//!
//! An OCR or vision program can give texts that it read from an image. They are untrusted, go
//! through the same parser and are marked.

pub mod adopt;
mod carried;
pub mod command;
mod convert;
pub mod defs;
pub mod error;
pub mod model;
mod place;
pub mod zone;

pub use adopt::{adopt, Accepted, Adoption};
pub use carried::{carried, AtBalloon, Carried};
pub use command::{execute, propose_balloons, ProposeEnv, ProposeEvent};
pub use defs::command_defs;
pub use error::ProposeError;
pub use model::{
    OcrCandidate, Origin, Proposal, Proposals, ProposeBalloons, Remark, SheetSummary, MAX_OCR_BYTES,
    MAX_OCR_CANDIDATES, MAX_PROPOSALS, RASTER_NEEDS_OCR,
};
pub use place::{BALLOON_RADIUS_CMM, CLEARANCE_CMM};
pub use zone::ZoneGrid;

/// Command and event ID.
pub const PROPOSE_BALLOONS: &str = "report.propose_balloons@1";
