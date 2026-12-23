//! Kernel constructions for Metrology Maven. Pure Rust, `f64`, single-threaded, no I/O, no
//! `unsafe`; floating-point primitives only through `fid-num` (KNP-1, CONSTITUTION §4).
//!
//! Modules land one spec leaf at a time; see `spec/krn/cons/`. This crate starts with the
//! construction contract ([`contract`], spec node `KRN.CONS.DECL`) that every construction
//! (operations, element builders, derived elements, relationships) implements.

pub mod auto_face;
pub mod auto_pair;
pub mod compound;
pub mod contract;
pub mod deriv_edge;
pub mod deriv_sect;
pub mod deriv_spt;
pub mod deriv_sys;
pub mod elem_fitc;
pub mod elem_prim;
pub mod elem_set;
pub mod elem_shape;
pub mod formula;
pub mod infer;
pub mod nominal;
pub mod ops_intlin;
pub mod ops_intquad;
pub mod ops_mid;
pub mod ops_offs;
pub mod ops_proj;
pub mod ops_table;
pub mod rel;
