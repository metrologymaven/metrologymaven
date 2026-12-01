//! Kernel constructions for Metrology Maven. Pure Rust, `f64`, single-threaded, no I/O, no
//! `unsafe`; floating-point primitives only through `fid-num` (KNP-1, CONSTITUTION §4).
//!
//! Modules land one spec leaf at a time; see `spec/krn/cons/`. This crate starts with the
//! construction contract ([`contract`], spec node `KRN.CONS.DECL`) that every construction
//! (operations, element builders, derived elements, relationships) implements.
//!
//! [`ops_proj`] (spec node `KRN.CONS.OPS.PROJ`) holds the orthogonal projections of a point, a
//! line or a circle onto a plane and of a point onto a line.

pub mod auto_pair;
pub mod contract;
pub mod elem_prim;
pub mod elem_shape;
pub mod ops_mid;
pub mod ops_proj;
