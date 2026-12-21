//! Journal-backed Proposal Inbox. Only the read and rejection commands are projected.
//! Applying, editing, explaining and gate dialogs are interactive shell controls.
#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

pub mod actions;
pub mod diff;
pub use fid_agent::impact::ObjectRead;
pub mod gates;
mod handlers;
pub mod list;
#[cfg(feature = "gui")]
pub mod panel;
pub mod stale;

pub use fid_bus::error::Untrusted;
pub use fid_view_defs::inbox_commands as command_defs;
pub use handlers::register;
pub use list::EntrySource;
pub type UntrustedText = Untrusted<String>;

use fid_bus::error::{BusError, Detail, InternalReason, ValidationReason};
use fid_canon::CValue;

fn obj<const N: usize>(items: [(&str, CValue); N]) -> CValue {
    CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}
fn field<'a>(o: &'a CValue, name: &str) -> Option<&'a CValue> {
    match o {
        CValue::Obj(map) => map.get(name),
        _ => None,
    }
}
fn text<'a>(o: &'a CValue, name: &str) -> Option<&'a str> {
    match field(o, name) {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}
fn journal_error() -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new("JournalUnavailable"))
}
fn validation(msg: &str) -> BusError {
    BusError::Validation(ValidationReason::Schema, Detail::new(msg))
}
