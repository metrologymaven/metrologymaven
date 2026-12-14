//! Create and edit characteristics (spec node `GDT.CHAR.MODEL.CMDS`).
//!
//! - [`state`]: [`GdtState`], the characteristics, governing specs and defaults profiles of a
//!   project, with `gdt.create_characteristic@1` and `gdt.edit_characteristic@1`.
//! - [`patch`]: [`FieldPatch`], the typed edit: field paths checked against the model's schema.
//! - [`event`]: [`CharEvent`], the one journal event of either command. It holds the whole
//!   characteristic after the change.
//! - [`replay`]: exact replay of these events, in journal order with those of `GDT.CHAR.SPEC` and
//!   `GDT.CHAR.DPROF`.
//! - [`defs`]: the registry definitions.
//!
//! Humans write the working branch, agents and scripts an overlay on it ([`super::dprof::Branch`]), as for
//! governing specs. A refused command and a dry run change nothing and journal nothing.

pub mod defs;
pub mod event;
pub mod patch;
pub mod replay;
pub mod state;

pub use defs::command_defs;
pub use event::CharEvent;
pub use patch::{FieldPatch, SetField};
pub use replay::{replay, step, CharReplayed};
pub use state::{CreateEnv, CreateRequest, Done, GdtState, PlanIndex, Stored};

use super::model::ModelError;
use super::qpid::IdentError;
use super::spec::SpecError;
use std::fmt;

/// Command ID of the create command.
pub const CREATE_COMMAND: &str = "gdt.create_characteristic@1";
/// Command ID of the edit command.
pub const EDIT_COMMAND: &str = "gdt.edit_characteristic@1";

/// Why a command was refused. [`CharError::code`] is the stable code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CharError {
    /// The characteristic is not one the model can hold (`invalid_fcf`, `invalid_characteristic`,
    /// `field_too_long`, `unknown_extension_owner`).
    Model(ModelError),
    /// From the identity rules (`identity_immutable`, `malformed_qpid`, `id_collision`, ...).
    Ident(IdentError),
    /// From governing-spec inheritance.
    Spec(SpecError),
    /// `plan_not_found`: the project has no such plan.
    PlanNotFound,
    /// `not_found`: no such characteristic on the caller's branch.
    NotFound,
    /// `unknown_field`: a characteristic has no field at this path.
    UnknownField { path: String },
    /// `field_absent`: this characteristic does not have what the path goes through, or has
    /// nothing to remove there.
    FieldAbsent { path: String },
    /// `bad_request`: a malformed parameter.
    BadRequest { reason: &'static str },
    /// `event_invalid`: a recorded event that cannot be read.
    Event { reason: &'static str },
}

impl CharError {
    /// Stable error code.
    pub fn code(&self) -> &'static str {
        match self {
            CharError::Model(e) => e.code(),
            CharError::Ident(e) => e.code(),
            CharError::Spec(e) => e.code(),
            CharError::PlanNotFound => "plan_not_found",
            CharError::NotFound => "not_found",
            CharError::UnknownField { .. } => "unknown_field",
            CharError::FieldAbsent { .. } => "field_absent",
            CharError::BadRequest { .. } => "bad_request",
            CharError::Event { .. } => "event_invalid",
        }
    }
}

impl fmt::Display for CharError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CharError::Model(e) => fmt::Display::fmt(e, f),
            CharError::Ident(e) => fmt::Display::fmt(e, f),
            CharError::Spec(e) => fmt::Display::fmt(e, f),
            CharError::PlanNotFound | CharError::NotFound => f.write_str(self.code()),
            // The path is the caller's text, so control characters are spelt out.
            CharError::UnknownField { path } | CharError::FieldAbsent { path } => {
                write!(f, "{}: {}", self.code(), path.escape_debug())
            }
            CharError::BadRequest { reason } | CharError::Event { reason } => write!(f, "{}: {reason}", self.code()),
        }
    }
}

impl std::error::Error for CharError {}

impl From<ModelError> for CharError {
    fn from(e: ModelError) -> CharError {
        CharError::Model(e)
    }
}
impl From<IdentError> for CharError {
    fn from(e: IdentError) -> CharError {
        CharError::Ident(e)
    }
}
impl From<SpecError> for CharError {
    fn from(e: SpecError) -> CharError {
        CharError::Spec(e)
    }
}
