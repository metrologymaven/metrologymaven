//! Edge estimation on wrapped meshes and clouds (spec node `SCAN.EDGE.EST`): further
//! [`crate::extract::EdgeMethod`]s behind the `extract_edge` interface, per D-028 option D.
//!
//! * [`silh`]: `projected_silhouette` (`SCAN.EDGE.EST.SILH`, D-028 option C).
//!
//! The tangency-break method (`SCAN.EDGE.EST.TANG`) and the default per data kind
//! (`SCAN.EDGE.EST.DEFS`) are not built yet.

pub mod silh;
