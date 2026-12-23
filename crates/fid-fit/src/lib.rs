//! Kernel fitting for Metrology Maven. Pure Rust, `f64`, single-threaded, no I/O, no
//! `unsafe`; floating-point primitives only through `fid-num` (KNP-1, CONSTITUTION §4).
//!
//! Modules land one spec leaf at a time; see `spec/krn/lsq/`. This crate starts with the
//! shared fit contract ([`contract`], spec node `KRN.LSQ.TRAIT`) that every fitting method
//! (least squares, minimum zone, envelope) implements, and the closed-form least-squares point,
//! line and plane fits ([`ls_lin`], spec node `KRN.LSQ.LIN`). [`tan_rock`] (spec node
//! `KRN.ENV.TAN.ROCK`) holds the tangential variant table and the rocking report shared by the
//! tangential fits; [`tan_plane`] (spec node `KRN.ENV.TAN.PLANE`) is the tangential plane in
//! its three variants. [`init`] (spec node `KRN.LSQ.INIT`) builds the deterministic starts of the
//! axial fits (cylinder, cone, torus), and [`ls_cyl`] (spec node `KRN.LSQ.AXIS.CYL`) is the
//! least-squares cylinder run from those starts. [`mcc_cyl`] (spec node `KRN.ENV.MCC.CYL`) is the
//! certified minimum circumscribed cylinder, [`mcc_cvx`] (spec node `KRN.ENV.MCC.CVX`) the smallest
//! enclosing 2D circle and sphere with a duality gap. [`ls_rnd`] (spec node `KRN.LSQ.RND`) holds the
//! least-squares 2D circle, 3D circle and sphere. [`ls_cone`] (spec node `KRN.LSQ.AXIS.CONE`)
//! is the least-squares cone, run from INIT's cone starts. [`plan2d_assign`] (spec node
//! `KRN.LSQ.PLAN2D.ASSIGN`) provides deterministic segment assignment and per-segment
//! residual statistics for compound planar profiles (slots, rounded rectangles). [`mic_tr`]
//! (spec node `KRN.ENV.MIC.TR`) is the trust region, the `unbounded_envelope` check and the
//! defined-primitives table of the maximum inscribed fits. [`xchk`] (spec node `KRN.ENV.XCHK`)
//! holds the solver-free cross-checks of the envelope fits: Welzl minimum enclosing circle and
//! sphere, and the Voronoi maximum inscribed circle in a convex region. [`mic_cirsph`] (spec node
//! `KRN.ENV.MIC.CIRSPH`) is the certified maximum inscribed 2D circle and sphere in that trust
//! region, with a global cross-check and the agreement test against the Voronoi circle, and
//! [`mic_cyl`] (spec node `KRN.ENV.MIC.CYL`) the cylinder with a proof over the region. [`tan_cyl`] (spec
//! node `KRN.ENV.TAN.CYL`) is the tangential cylinder in a bore or around a shaft. [`ls_slot`] and
//! [`ls_rect`] (spec nodes `KRN.LSQ.PLAN2D.SLOT` and `.RECT`) fit slots and rectangles in a plane. [`ls_ell`]
//! (spec node `KRN.LSQ.PLAN2D.ELL`) is the least-squares orthogonal-distance ellipse in a plane.
//! The minimum-zone (Chebyshev) fits are [`mz_flat`] (spec node `KRN.MZ.LIN.FLAT`: 2D
//! line and plane, with a caliper or subgradient-margin global test), [`mz_line3`] (spec node
//! `KRN.MZ.LIN.LINE3`: 3D line, the smallest enclosing cylinder's axis and diameter with a proven
//! lower bound),
//! [`mz_circ`] (spec node `KRN.MZ.RND.CIRC`: 2D circle, with the agreement check against the
//! exact Voronoi circle of [`vor`], spec node `KRN.MZ.VOR`) and [`mz_cyl`] (spec node
//! `KRN.MZ.RND.CYL`: cylinder, with a lower bound of the width over every axis direction) and
//! [`mz_sph`] (spec node `KRN.MZ.RND.SPH`: sphere, with a guard on the largest empty cap).

// `FitError` wraps `fid_solv::nlls::SolverError` by value (about 150 bytes, see the note in
// `fid-solv`). It is returned at most once per fit, never in a loop, and boxing it would add an
// infallible allocation on the error path, so the size lint is allowed for this crate.
#![allow(clippy::result_large_err)]

mod axis_map;
pub mod axis_span;
mod basin;
pub mod cards;
mod cheb;
pub mod contract;
pub mod held_cyl;
pub mod init;
pub mod ls_cone;
pub mod ls_cyl;
pub mod ls_ell;
pub mod ls_lin;
pub mod ls_parab;
pub mod ls_poly;
mod ls_prof;
pub mod ls_rect;
pub mod ls_rnd;
pub mod ls_slot;
pub mod ls_spline;
pub mod ls_torus;
pub mod mcc_cvx;
pub mod mcc_cyl;
pub mod mic_cirsph;
pub mod mic_cyl;
pub mod mic_tr;
pub mod mz_circ;
pub mod mz_cone;
pub mod mz_curve;
pub mod mz_cyl;
pub mod mz_ell;
pub mod mz_flat;
pub mod mz_line3;
pub mod mz_plan;
pub mod mz_sph;
pub mod mz_table;
pub mod plan2d_assign;
pub mod proof;
mod radial;
pub mod tan_cyl;
mod tan_l2;
pub mod tan_line;
pub mod tan_plane;
pub mod tan_rock;
pub mod vor;
pub mod xchk;
