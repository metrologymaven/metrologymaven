//! `fid-verify`, the standalone verifier of Metrology Maven Result Packages (spec subsystem
//! `TRUST.VERIFY`): free, offline, without a licence check.
//!
//! - [`report`]: the verification report, its verdict and its exit code (spec node
//!   `TRUST.VERIFY.REPORT`).
//! - [`command`]: `verify.package@1`, which runs the checks on a package (spec node
//!   `TRUST.VERIFY.CLI`).
//! - [`mcp`]: the same checks as tools for an AI client (spec node `TRUST.VERIFY.MCP`).
//! - [`cli`]: the command line of the program `fid-verify` and of `fid verify package`.

pub mod cli;
pub mod command;
pub mod mcp;
pub mod report;
