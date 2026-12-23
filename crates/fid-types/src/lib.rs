//! Shared vocabulary of Metrology Maven. Every crate uses these types instead of
//! redefining them, so the wire strings stay identical everywhere.
//!
//! - [`Determinism`] and [`SideEffect`]: the closed classes of CONSTITUTION §4 and §3;
//! - [`PrincipalKind`]: the six principal kinds a bus session runs as (CORE.BUS.PRIN);
//! - [`is_principal_id`]: which texts can be the ID of a principal, a SID of Windows among them;
//! - [`Digest`]: `sha256:` followed by 64 lowercase hex digits;
//! - [`CommandName`] and [`CommandId`]: registry command IDs `name@major` (CONSTITUTION §3);
//! - [`text`]: the code points untrusted display text may not hold (one table for the bus and
//!   the importers);
//! - [`reason_text`]: the plain words for the reason codes of a result (one table for reports, the
//!   app and the command line);
//! - [`kinds`]: whether a value and its limits are both sizes or both deviations (one rule for decisions, imports and
//!   reports);
//! - [`Untrusted`]: taint wrapper for external/client data crossing the C6 trust boundary.
//!
//! No dependencies, no serde: every type has `as_str` / `parse` over its wire string.
//! Errors are one small enum, [`TypesError`], with stable codes.

pub mod actor;
mod class;
mod command;
mod digest;
mod error;
mod kept;
pub mod kinds;
mod principal;
mod reason;
pub mod text;
mod untrusted;

pub use class::{Determinism, PrincipalKind, SideEffect};
pub use command::{CommandId, CommandName};
pub use digest::Digest;
pub use error::TypesError;
pub use kept::{kept_path, FILE_LABEL};
pub use principal::{is_principal_id, MAX_PRINCIPAL_ID_BYTES};
pub use reason::{reason_text, REASONS, UNKNOWN_REASON};
pub use untrusted::Untrusted;
