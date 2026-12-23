//! Standalone verifier replay of Metrology Maven Result Packages (spec node `TRUST.REPLAY`).
//!
//! Modules land one spec leaf at a time:
//! - [`compare`]: replay outcome classification and package aggregation
//!   (`TRUST.REPLAY.COMPARE`);
//! - [`select`]: replayable-set selection, the replay plan and `NOT_REPLAYABLE` reasons
//!   (`TRUST.REPLAY.SELECT`);
//! - [`kart`]: offline kernel artifact lookup chain (`package -> bundled -> cache`,
//!   `TRUST.REPLAY.KART.LOOKUP`);
//! - [`sandbox`]: the WASM kernel sandbox with digest check, import allowlist, fuel, memory and
//!   wall-clock limits (`TRUST.REPLAY.SANDBOX`);
//! - [`run`]: the four together, for a whole package (`TRUST.REPLAY.RUN`);
//! - [`value`]: the kernel call behind a value of a project (`TRUST.REPLAY.VALUE`).

pub mod compare;
pub mod kart;
pub mod run;
pub mod sandbox;
pub mod select;
pub mod value;
