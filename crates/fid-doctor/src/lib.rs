//! `fid-doctor`: environment diagnostics (domain `PLAT.DOCTOR`).
//!
//! - [`probe`]: offline, bounded environment probes behind the [`probe::Env`] trait,
//!   [`probe::RealEnv`] for Tier 1 OSes, [`probe::FakeEnv`] fed from recorded JSON snapshots,
//!   and the [`probe::EnvSnapshot`] schema (spec node `PLAT.DOCTOR.PROBE`).
//! - [`lookup`]: the pure tier and hardware-profile verdicts, [`lookup::assess`], and the
//!   overall outcome with its exit code (spec node `PLAT.DOCTOR.LOOKUP`).
//! - [`report`]: the versioned report JSON, its text view, redaction of identifying strings
//!   and bounded parsing (spec node `PLAT.DOCTOR.REPORT`).
//! - [`cmd`]: the two commands `doctor.run_check@1` and `doctor.show_report@1` and the
//!   `fid doctor` command line (spec node `PLAT.DOCTOR.CMD`).
//! - [`install_check`]: `--check-install`, the comparison of the installed files with the install
//!   manifest (spec node `PLAT.DOCTOR.HOSTCHK.INSTALL`).
//!
//! Constraints: CONSTITUTION §8 (no `unsafe`, no panics, bounded inputs), C7 (offline, zero
//! network requests, no user name / host name / serial numbers / MAC addresses).

#![forbid(unsafe_code)]

pub mod cmd;
pub mod install_check;
pub mod lookup;
pub mod probe;
pub mod report;
