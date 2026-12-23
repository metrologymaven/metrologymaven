//! Result Package export content assembly (spec node `TRUST.PKG.CONTENT`, feature `export`).
//!
//! - [`evid`] (`TRUST.PKG.CONTENT.EVID`): evidence-tier application, streamed point-set
//!   gathering with SHA-256 verification and deduplication, and interpretation register and
//!   roster gathering (D-045).
//! - [`jseg`] (`TRUST.PKG.CONTENT.JSEG`): the journal segment behind the included results and
//!   the checkpoint that anchors it.
//! - [`values`] and [`export`] (`TRUST.PKG.EXPORT`): the package of values of a project, and the declaration of the
//!   command that writes one.

pub mod evid;
pub mod export;
pub mod jseg;
pub mod values;
