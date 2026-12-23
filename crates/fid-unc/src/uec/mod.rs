//! Declared uncertainties and the explanation of an uncertainty.
//!
//! - `unc.declare_uncertainty@1` (W2, `UNC.UEC.DECL`): states an expanded uncertainty for
//!   a characteristic. The result is a UEC-1 statement with method `DECLARED`.
//! - `unc.show_statement@1` (R0) and `unc.explain_result@1` (R0, `UNC.UEC.EXPL`): the statement of
//!   a result, and what it means, what contributes to it or what is missing.
//!
//! **A declaration is a claim.** It never replaces an evaluated uncertainty: [`Declarations`]
//! gives it to a result only when that result has none, or only a claimed one. It stays labelled
//! as claimed in every decision (`fid-kdec`). What an agent or a script declares is a proposal
//! (`provenance.proposal`): the release gate refuses it until somebody answers for it: a person who declares it, or anybody with `adopt` (D-072).
//!
//! **Numbers.** The authored decimals are kept in the event. `U` is converted to the coherent SI
//! unit with one correct rounding (`core.unit.normalise@1.0.0`), and nothing else is computed:
//! no standard uncertainty is derived from `U / k`.
//!
//! **The model reference** is `um:declared/<characteristic>@1.0.0`, with the bytes that a
//! statement cannot hold percent-encoded, and the digest is that of the declared values.
//!
//! The time of a declaration is that of its journal entry.

mod command;
mod declare;
mod explain;

pub use command::{
    command_defs, declare_uncertainty, dispatch, explain_result, show_statement, DeclareJournal, DeclareParams,
    DeclareResult, ExplainParams, ShowParams, StatementDocument, UecCtx, DECLARE_UNCERTAINTY, EXPLAIN_RESULT,
    SHOW_STATEMENT,
};
pub(crate) use declare::{is_open, not_evaluated};
pub use declare::{replay, Declarations, DeclareEvent, Declared, InForce, MAX_EVENT_BYTES, MAX_SOURCE_CHARS};
pub use explain::{fix_commands, ContributorRow, Explanation, FixAction, MethodFacts, DEFAULT_TOP, MAX_TOP};

use crate::results::ResultsError;
use fid_types::Digest;
use std::fmt;

/// Every refusal, each with a stable code. A refused command commits nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UecError {
    /// Parameters break the schema of the command.
    BadParams { detail: &'static str },
    /// The class, author-kind or branch rule refuses the caller.
    PolicyRefused { reason: &'static str },
    /// The project does not have the characteristic or result, or cannot say.
    Project(ResultsError),
    /// A number is not a decimal, not finite or not above zero.
    InvalidNumber { field: &'static str },
    /// The unit is no unit of the characteristic's quantity.
    UnitMismatch,
    /// The source text is longer than [`MAX_SOURCE_CHARS`] characters.
    SourceTooLong,
    /// `top` is outside 1 to [`MAX_TOP`].
    TopOutOfRange,
    /// No statement of the project has this digest.
    StatementNotFound,
    /// The journal did not take the event.
    Journal(String),
    /// Recorded bytes do not hold together.
    BadEvent(&'static str),
    /// A broken invariant (a bug); nothing was committed.
    Internal(&'static str),
}

impl UecError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            UecError::BadParams { .. } => "bad_params",
            UecError::PolicyRefused { .. } => "policy_refused",
            UecError::Project(e) => e.code(),
            UecError::InvalidNumber { .. } => "invalid_number",
            UecError::UnitMismatch => "unit_mismatch",
            UecError::SourceTooLong => "source_too_long",
            UecError::TopOutOfRange => "top_out_of_range",
            UecError::StatementNotFound => "statement_not_found",
            UecError::Journal(_) => "journal_failed",
            UecError::BadEvent(_) => "bad_event",
            UecError::Internal(_) => "internal",
        }
    }
}

impl fmt::Display for UecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        match self {
            UecError::BadParams { detail: x }
            | UecError::PolicyRefused { reason: x }
            | UecError::InvalidNumber { field: x }
            | UecError::BadEvent(x)
            | UecError::Internal(x) => write!(f, "{code}: {x}"),
            UecError::Project(e) => write!(f, "{e}"),
            UecError::Journal(x) => write!(f, "{code}: {x}"),
            UecError::SourceTooLong => write!(f, "{code}: at most {MAX_SOURCE_CHARS} characters"),
            UecError::TopOutOfRange => write!(f, "{code}: 1 to {MAX_TOP}"),
            UecError::StatementNotFound => write!(f, "{code}: no result or declaration of this project has it"),
            UecError::UnitMismatch => f.write_str(code),
        }
    }
}

impl std::error::Error for UecError {}

impl From<ResultsError> for UecError {
    fn from(e: ResultsError) -> UecError {
        UecError::Project(e)
    }
}

/// `text` as one token of a statement: printable ASCII without space, `"` and `\`. Any other byte,
/// and `%`, is written as `%XX`. Text too long for a statement is replaced by its digest, so
/// different texts stay different.
pub(crate) fn token(prefix: &str, text: &str) -> String {
    let mut out = prefix.to_owned();
    for b in text.bytes() {
        if (0x21..=0x7e).contains(&b) && !matches!(b, b'"' | b'\\' | b'%') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    if out.len() > 256 {
        format!("{prefix}{}", Digest::from_bytes(fid_canon::digest_bytes(text.as_bytes()).0))
    } else {
        out
    }
}
