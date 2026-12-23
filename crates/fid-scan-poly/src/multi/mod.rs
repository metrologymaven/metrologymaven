//! Multi-scan merge meshing (`SCAN.POLY.MULTI`): overlap detection between registered scans,
//! `SCAN.POLY.MULTI.OVLP` ([`overlap`]), and the choice of the scan that represents the surface where
//! they overlap, `SCAN.POLY.MULTI.REDUCE` ([`reduce`]).

pub mod overlap;
pub mod reduce;
