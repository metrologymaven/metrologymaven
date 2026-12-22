//! Cut, clip, merge and invert operations (spec node `SCAN.MESHOP.CUT`).
//!
//! Implemented leaves: `SCAN.MESHOP.CUT.INVERT` (see [`invert`]), `SCAN.MESHOP.CUT.PLANE` (see
//! [`plane`]), `SCAN.MESHOP.CUT.MERGE` (see [`merge`]) and `SCAN.MESHOP.CUT.CURVE` (see [`curve`]).

pub mod curve;
pub mod invert;
pub mod merge;
pub mod plane;
