//! Generators of the Open Reference Suites (`UNC.ORS`).
//!
//! They write published formats only: `ors-case/v1` and `ors-suite/v1` (`fid-ors`), with an
//! `rdl-dataset/v1` record in each case (`fid-rdl`). The solvers under test are not linked, so a
//! mistake in one cannot get into its own reference. This crate is for the makers of a suite; no
//! shipped program links it.
//!
//! - [`rigid`]: rotations and the solution of alignment equations in 256-bit numbers.
//! - [`aln_exact`]: alignments whose solution is known exactly (`UNC.ORS.ALN.EXACT`).
//! - [`aln_best`]: best fits with residuals that do not move the solution (`UNC.ORS.ALN.BEST`).
//! - [`aln_constr`]: best fits with locks or weights (`UNC.ORS.ALN.CONSTR`).

pub mod aln_best;
pub mod aln_constr;
pub mod aln_exact;
mod common;
pub mod rigid;
