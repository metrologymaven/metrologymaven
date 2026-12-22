//! Section curves of nominal surfaces (spec node `KRN.CONS.DERIV.SECT`).
//!
//! [`model`] (`KRN.CONS.DERIV.SECT.MODEL`) holds what every kind of surface shares: the oriented
//! cutting plane, the parameters, the branch types with their canonical order, the work limits and the
//! mapping of errors. The cuts of meshes, analytic faces and NURBS faces are not built yet.

pub mod model;

pub use model::*;
