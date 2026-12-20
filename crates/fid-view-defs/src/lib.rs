//! Model-layer declarations for VIZ.INBOX and VIZ.CAPTURE.REC.REDACT.
//! The registry collector and the viewer use exactly the same schemas.

mod inbox;
pub mod interaction;
pub mod named;
mod redaction;

pub use inbox::command_defs as inbox_commands;
pub use redaction::redaction_settings;
