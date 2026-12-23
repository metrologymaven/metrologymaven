//! Uncertainty commands of Metrology Maven (layer L2, outside the kernel).
//!
//! - [`contrib`]: the `contributor/v1` contract, sub-graph expansion (`expand`),
//!   library loader, and read commands `unc.list_contributor@1` and
//!   `unc.show_contributor@1` (spec node `UNC.MODEL.CONTRIB.CONTRACT`), and the shipped
//!   stylus qualification contributor `uc:stylus-qual@1.0.0` ([`contrib::stylus`],
//!   `UNC.MODEL.CONTRIB.STYLUS`).
//! - [`model_store`]: the project store of Uncertainty Model versions and the commands
//!   `unc.create_model@1`, `unc.validate_model@1` and `unc.show_model@1` (spec node
//!   `UNC.MODEL.GRAPH.STORE`), with version immutability, release-manifest provenance and
//!   [`model_store::resolve`] for engines.
//! - [`subst`]: ISO 15530-3 calibrated-workpiece substitution inputs, procedure profiles
//!   and condition checks (`UNC.MODEL.SUBST.INPUT`).
//!
//! - [`inputs`]: what the inputs of a bound model are for a result, before propagation (D-089).
//! - [`propagate`]: `unc.propagate_lpu@1` (`UNC.PROP.LPU.CMD`) and `unc.propagate_mcm@1`
//!   (`UNC.PROP.MCM.CMD`), the choice between them and the attached statement (`UNC.PROP.SELECT`).
//! - [`results`]: what the commands read of a project, given by the host.
//! - [`uec`]: declared uncertainties (`UNC.UEC.DECL`) and the explanation of an uncertainty
//!   (`UNC.UEC.EXPL`).
//!
//! The kernel types, canonical form, digest and validation of a model are in `fid-kunc`
//! (`model`); this crate adds storage, contributors, substitution checks, the journal, the
//! principal and the surfaces.

pub mod contrib;
pub mod inputs;
pub mod model_bind;
pub mod model_store;
pub mod propagate;
pub mod results;
pub mod subst;
pub mod uec;
