//! Which Uncertainty Model evaluates which characteristic, and who accepted a model
//! (`UNC.MODEL.BIND`).
//!
//! - `unc.bind_model@1` (W2) binds a stored model to characteristics. A stored model was validated
//!   when it was created, and its bytes are verified again here.
//! - `unc.adopt_model@1` (W2) records that somebody accepts one exact digest. Nothing waits for it (D-072).
//!
//! **The map** says where each input of the model gets its value, and leaves none out
//! (`input_unmapped`):
//!
//! | Path | The input is |
//! |---|---|
//! | `value` | the value of the result of the characteristic that is evaluated |
//! | `<characteristic>.value` | the value of the result of that characteristic |
//! | `model` | what the model says: its own distribution and source, for example a contributor's |
//!
//! An input that stays as the model has it has to be named too, so nobody finds out later that a
//! temperature was never connected. `<characteristic>.value` with one of several bound
//! characteristics is refused: it would evaluate the others with the value of that one.
//!
//! **A binding is for what comes after it.** A new one takes the place of the old one, which stays
//! readable ([`ModelBindings::history`]). An uncertainty statement carries its own model reference, so
//! no binding changes what an existing one says.
//!
//! # What is open
//!
//! - **No uncertainty is attached to a result yet.** `unc.propagate_lpu@1` shows what a binding gives, and
//!   compares the units again; `UNC.PROP.SELECT` will attach it.
//! - **Agents.** They write to their agent branch, and the host does not hold the state of such a
//!   branch or bring one to the working branch yet. So AC-3 is met by these functions and not through
//!   the program.
//! - `adopted_at` is the time of the journal entry and is not repeated here, and a project has one
//!   plan, so a binding does not name it. Both differ from the Design of the leaf.

mod command;
mod event;

pub use command::{
    adopt_model, bind_model, command_defs, dispatch, AdoptParams, AdoptResult, BindCtx, BindParams, BindResult,
    BindRow, ModelBindJournal, ADOPT_MODEL, BIND_MODEL, MAX_CHARS, MAX_MAP,
};
pub use event::{output_index, replay, BindingEvent, Bound, ModelBindings, Path, MAX_EVENT_BYTES};

use crate::model_store::StoreError;
use crate::results::ResultsError;
use fid_kunc::prop::estimates::ONE_SIDED;
use std::fmt;

/// Every refusal, each with a stable code. A refused command commits nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindError {
    /// Parameters break the schema of the command.
    BadParams { detail: &'static str },
    /// The class, author-kind or branch rule refuses the caller.
    PolicyRefused { reason: &'static str },
    /// No stored, that is validated, model has this reference.
    ModelNotValid(String),
    /// The reference has another digest than the stored model, or no digest where one is needed.
    DigestMismatch,
    /// The project does not have the characteristic, or cannot say.
    Project(ResultsError),
    /// An input of the model is not in the map.
    InputUnmapped { input: String },
    /// This input would get the same measured value as another one.
    ValueUsedTwice { input: String },
    /// This input would get a measured value, and its distribution has an end at exactly zero.
    OneSidedMapped { input: String },
    /// The map names something the model does not have.
    InputUnknown { input: String },
    /// The quantity of an input or of the output is not that of the characteristic.
    QuantityMismatch { node: String },
    /// The model has several outputs and none, or more than one, is for the characteristic.
    OutputUnclear { characteristic: String },
    /// The model is made for one place of a scan, and this would be another one.
    OnePlaceOnly { characteristic: String, other: String },
    /// The characteristics have exactly this binding already.
    BindingUnchanged,
    /// The model needs no adoption: a person made it, or somebody adopted it.
    NotAProposal,
    /// The journal did not take the event.
    Journal(String),
    /// Recorded bytes do not hold together.
    BadEvent(&'static str),
    /// A broken invariant (a bug); nothing was committed.
    Internal(&'static str),
}

impl BindError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            BindError::BadParams { .. } => "bad_params",
            BindError::PolicyRefused { .. } => "policy_refused",
            BindError::ModelNotValid(_) => "model_not_valid",
            BindError::DigestMismatch => "digest_mismatch",
            BindError::Project(e) => e.code(),
            BindError::InputUnmapped { .. } => "input_unmapped",
            BindError::InputUnknown { .. } => "input_unknown",
            BindError::ValueUsedTwice { .. } => "value_used_twice",
            BindError::OneSidedMapped { .. } => ONE_SIDED,
            BindError::QuantityMismatch { .. } => "quantity_mismatch",
            BindError::OutputUnclear { .. } => "output_unclear",
            BindError::OnePlaceOnly { .. } => "one_place_only",
            BindError::BindingUnchanged => "binding_unchanged",
            BindError::NotAProposal => "not_a_proposal",
            BindError::Journal(_) => "journal_failed",
            BindError::BadEvent(_) => "bad_event",
            BindError::Internal(_) => "internal",
        }
    }
}

impl fmt::Display for BindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        match self {
            BindError::BadParams { detail: x }
            | BindError::PolicyRefused { reason: x }
            | BindError::BadEvent(x)
            | BindError::Internal(x) => write!(f, "{code}: {x}"),
            BindError::InputUnmapped { input } => {
                write!(f, "{code}: {input}; to keep what the model says of it, add --map {input}:model")
            }
            BindError::OneSidedMapped { input } => write!(
                f,
                "{code}: {input} describes an effect in one direction only, and a value would take its mean away; \
                 map it to model and the value to another input"
            ),
            BindError::OnePlaceOnly { characteristic, other } => write!(
                f,
                "{code}: this model is for one place of a scan, because a turn of the alignment counts more the \
                 farther the place is from its centre, so it cannot be for {characteristic} and for {other}, \
                 which it was named for before or in the same call; make a model for each place with \
                 unc.derive_place_model@1, and if {other} was a mistake, make this one again with another semver"
            ),
            BindError::ModelNotValid(x)
            | BindError::Journal(x)
            | BindError::InputUnknown { input: x }
            | BindError::ValueUsedTwice { input: x }
            | BindError::QuantityMismatch { node: x }
            | BindError::OutputUnclear { characteristic: x } => write!(f, "{code}: {x}"),
            BindError::Project(e) => write!(f, "{e}"),
            _ => f.write_str(code),
        }
    }
}

impl std::error::Error for BindError {}

impl From<ResultsError> for BindError {
    fn from(e: ResultsError) -> BindError {
        BindError::Project(e)
    }
}

impl From<StoreError> for BindError {
    fn from(e: StoreError) -> BindError {
        match e {
            StoreError::DigestMismatch { .. } => BindError::DigestMismatch,
            StoreError::PolicyRefused { reason } => BindError::PolicyRefused { reason },
            StoreError::BadParams { detail } => BindError::BadParams { detail },
            e => BindError::ModelNotValid(e.to_string()),
        }
    }
}
