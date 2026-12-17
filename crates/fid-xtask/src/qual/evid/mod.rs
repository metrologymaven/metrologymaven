//! The verification evidence of a release (`QUAL.EVID`).
//!
//! - [`anom`]: the list of known anomalies and its check.
//! - [`assemble`]: the bundle of a release, made from the reports of the project's checks.

pub mod anom;
pub mod assemble;
