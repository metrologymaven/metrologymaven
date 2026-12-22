//! Section curves of nominal surfaces (spec node `KRN.CONS.DERIV.SECT`).
//!
//! [`model`] (`KRN.CONS.DERIV.SECT.MODEL`) holds what every kind of surface shares: the oriented
//! cutting plane, the parameters, the branch types with their canonical order, the work limits and the
//! mapping of errors. [`analytic`] (`KRN.CONS.DERIV.SECT.ANALYTIC`) cuts planes and cylinders, and
//! [`stitch`] joins the pieces of a body. [`mesh`] (`KRN.CONS.DERIV.SECT.MESH`) cuts triangle meshes. The
//! cuts of the other surfaces are not built yet.

pub mod analytic;
pub mod mesh;
pub mod model;
mod spline;
pub mod stitch;

pub use analytic::{cut_analytic_face, cut_single_analytic_face};
pub use mesh::{cut_mesh, cut_mesh_view};
pub use model::*;
pub use stitch::cut_cad_body;
