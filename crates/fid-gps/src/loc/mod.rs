//! Location, orientation and run-out support (spec node `GDT.LOC`). Today it holds:
//!
//! - [`derive`] (`GDT.LOC.DERIV.TYPES`): the derived-element type (axis, median line, median
//!   surface, median points) with the producing algorithm ID, the `derive()` dispatch on the
//!   chain's reduction operator through a registry keyed by algorithm ID, and the typed
//!   derivation failure reasons.
//! - [`derive::axis`] (`GDT.LOC.DERIV.AXIS`): the axis of a cylinder or cone associated with
//!   the `fid-fit` fit the chain names, oriented to the nominal direction and bounded by the
//!   extent of the points, registered in [`derive::DeriveRegistry::builtin`].
//! - [`payload`] (`GDT.LOC.LRES`): the result shape of orientation and location, and the
//!   deviations along the axes of a datum reference frame.
//! - [`pose`]: the placement of a zone that the datums leave free, where it has an exact answer
//!   (the part of `GDT.ZONE.POSE` that needs no iteration).
//! - [`orient`] (`GDT.LOC.ORIENT.ZONE`): the value of parallelism, perpendicularity and
//!   angularity.
//! - [`position`] (`GDT.LOC.POS.RFS`): the value of position regardless of feature size.

pub mod derive;
pub mod orient;
pub mod payload;
pub mod pose;
pub mod position;
