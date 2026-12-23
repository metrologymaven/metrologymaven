//! Edge estimation on wrapped meshes and clouds (spec node `SCAN.EDGE.EST`): further
//! [`crate::extract::EdgeMethod`]s behind the `extract_edge` interface, per D-028 option D.
//!
//! * [`silh`]: `projected_silhouette` (`SCAN.EDGE.EST.SILH`, D-028 option C).
//! * [`tang`]: `tangency_break` (`SCAN.EDGE.EST.TANG`, D-028 option A).
//!
//! * [`defaults`]: the method when none is named (`SCAN.EDGE.EST.DEFS`).

pub mod defaults;
pub mod silh;
pub mod tang;
