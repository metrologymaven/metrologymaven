//! Qualification repository checks (`QUAL`).
//!
//! - [`cra`]: the paperwork of the EU Cyber Resilience Act.
//! - [`evid`]: the verification evidence of a release.
//! - [`sbom_complete`]: whether the SBOMs of a release miss nothing.
//! - [`threat`]: the threat register.
//! - [`vap`]: Validation Accelerator Pack checks.
//! - [`vex`]: which vulnerabilities of components matter for the product.
//! - [`vuln_scan`]: which components have a known vulnerability, and whether a release may go out.

pub mod cra;
pub mod evid;
pub mod input;
pub mod sbom_complete;
pub mod threat;
pub mod vap;
pub mod vex;
pub mod vuln_scan;
