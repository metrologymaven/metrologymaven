//! Qualification repository checks (`QUAL`).
//!
//! - [`evid`]: the verification evidence of a release.
//! - [`threat`]: the threat register.
//! - [`vap`]: Validation Accelerator Pack checks.
//! - [`vex`]: which vulnerabilities of components matter for the product.

pub mod evid;
pub mod input;
pub mod threat;
pub mod vap;
pub mod vex;
