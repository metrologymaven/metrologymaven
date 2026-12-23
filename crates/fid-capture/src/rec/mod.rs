//! Recording sessions and their governance (spec node `VIZ.CAPTURE.REC`).
//!
//! - [`policy`]: recording-policy keys and policy evaluation (`VIZ.CAPTURE.REC.POLICY`).
//! - [`session`]: what a recording is and what takes part in one (`VIZ.CAPTURE.REC.SESSION`).

pub mod indic;
pub mod policy;
pub mod redact;
pub mod session;
