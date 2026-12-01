//! Kernel constructions for Metrology Maven. Pure Rust, `f64`, single-threaded, no I/O, no
//! `unsafe`; floating-point primitives only through `fid-num` (KNP-1, CONSTITUTION §4).
//!
//! Modules land one spec leaf at a time; see `spec/krn/cons/`. This crate starts with the
//! construction contract ([`contract`], spec node `KRN.CONS.DECL`) that every construction
//! (operations, element builders, derived elements, relationships) implements.
//! [`ops_intlin`] (spec node `KRN.CONS.OPS.INTLIN`) holds the linear intersections: two lines
//! (2D or 3D, with the skew-line rule), a line and a plane, two planes and three planes.

pub mod auto_pair;
pub mod contract;
pub mod elem_prim;
pub mod elem_shape;
pub mod ops_intlin;
pub mod ops_mid;
pub mod ops_offs;
pub mod ops_proj;
