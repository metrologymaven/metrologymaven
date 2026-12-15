//! `fid-verify`, the standalone verifier of Metrology Maven Result Packages (spec subsystem
//! `TRUST.VERIFY`): free, offline, without a licence check.
//!
//! - [`report`]: the verification report, its verdict and its exit code (spec node
//!   `TRUST.VERIFY.REPORT`).
//!
//! The program itself (`TRUST.VERIFY.CLI`) is not built yet.

pub mod report;
