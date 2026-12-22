//! Characteristics from balloons (`RPT.BALLOON.CHAR`): `report.add_char_balloon@1` (`W2`) creates
//! a characteristic from a callout of the drawing and places its balloon, as one change with one
//! event.
//!
//! The rules are those of the two domains. `GDT.CHAR.MODEL.CMDS` checks the characteristic, gives
//! it an identity and hands down the governing spec; `RPT.BALLOON.REG` checks and numbers the
//! balloon. Their errors are passed through unchanged. This module adds three of its own:
//!
//! - the drawing's dialect must be stated (`report.dialect_missing`);
//! - it must be the dialect of the governing spec handed down (`report.dialect_conflict`);
//! - the kind must be one whose requirement the model can hold (`report.char_type_unsupported`).
//!
//! The event ([`CharBalloonEvent`]) holds the event of either domain. The balloon register keeps it
//! in its own journal; [`replay`] runs it again for both.

pub mod command;
pub mod defs;
pub mod error;
pub mod event;
pub mod replay;

pub use command::{add_char_balloon, execute, AddCharBalloon, CharBalloon, CharBalloonEnv, CharsOn};
pub use defs::command_defs;
pub use error::CharBalloonError;
pub use event::CharBalloonEvent;
pub use replay::{replay, replay_next, CharBalloonReplay, ReplaySources};

/// Command and event ID.
pub const ADD_CHAR_BALLOON: &str = "report.add_char_balloon@1";
