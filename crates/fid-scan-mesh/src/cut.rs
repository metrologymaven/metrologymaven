//! Cut, clip, merge and invert operations (spec node `SCAN.MESHOP.CUT`).
//!
//! Implemented leaves: `SCAN.MESHOP.CUT.INVERT` (see [`invert`]), `SCAN.MESHOP.CUT.PLANE` (see
//! [`plane`]) and `SCAN.MESHOP.CUT.MERGE` (see [`merge`]). The curve leaf is not built yet.

pub mod invert;
pub mod merge;
pub mod plane;
