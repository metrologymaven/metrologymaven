//! Kernel operators of the first-party contributor library. Spec node `UNC.MODEL.CONTRIB`
//! (kernel children).
//!
//! A contributor (`contributor/v1`, `UNC.MODEL.CONTRIB.CONTRACT`, crate `fid-unc`) is a data
//! file whose sub-graph template names kernel operators. This module holds those operators.
//! Implemented: `UNC.MODEL.CONTRIB.STYLUS` (the effective stylus tip radius uncertainty from a
//! probe qualification, `unc.contrib.stylus_radius@1.0.0`, see [`stylus`]) and
//! `UNC.MODEL.CONTRIB.THERM` (the length deviation of a part and a scale away from 20 °C,
//! `unc.contrib.thermal@1.0.0`, see [`thermal`]) and `UNC.MODEL.CONTRIB.LIN` (the weighted sum that joins a
//! budget, `unc.op.linear@1.0.0`, see [`linear`]) and `UNC.MODEL.CONTRIB.PROD` (products and quotients,
//! `unc.op.product@1.0.0`, see [`product`]) and `UNC.MODEL.CONTRIB.CIRC` (`unc.op.fit_circle@1.0.0`, see [`circle`]).
//! [`pair`] has the numbers of `UNC.MODEL.CONTRIB.PAIR` and is no operator. [`operators`] makes the others algorithms of the kernel table and
//! says what a propagation has to know about each. The contributor data files and their
//! expansion live in `fid-unc` (module `contrib`).
//!
//! The inputs are values from certificates, qualification records, data sheets and readings
//! (claimed data). A result of these operators is derived from those claims; it is never a measured
//! uncertainty, and the caller keeps the source references (D-045).

pub mod circle;
pub mod linear;
pub mod operators;
pub mod pair;
pub mod product;
pub mod stylus;
pub mod thermal;
