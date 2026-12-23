//! Model-layer declarations for VIZ.INBOX and VIZ.CAPTURE.REC.REDACT.
//! The registry collector and the viewer use exactly the same schemas.

pub mod capture;
pub mod edits;
mod inbox;
pub mod interaction;
pub mod labels;
pub mod named;
pub mod pick;
#[cfg(feature = "settings")]
mod points;
#[cfg(feature = "settings")]
mod redaction;
#[cfg(feature = "settings")]
mod units;
#[cfg(feature = "settings")]
pub use points::point_settings;
#[cfg(feature = "settings")]
pub use units::unit_settings;

pub use inbox::command_defs as inbox_commands;
#[cfg(feature = "settings")]
pub use redaction::redaction_settings;

pub mod scan;
