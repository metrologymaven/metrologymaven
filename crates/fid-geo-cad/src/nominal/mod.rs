//! Nominal elements from CAD faces, edges and vertices (spec node `GEO.CAD.NOMINAL`).
//!
//! - [`types`]: [`NominalElement`], [`NominalKind`], [`NominalParams`], [`Extent`],
//!   [`Material`], [`Method`] and [`DirectResult`] (`GEO.CAD.NOMINAL.DIRECT`).
//! - [`direct`]: [`map_face`], [`map_edge`] and [`map_vertex`], analytic geometry copied
//!   exactly, never approximated (`GEO.CAD.NOMINAL.DIRECT`).
//! - [`recog`]: [`recognise_face`] and [`recognise_edge`], the single entry point: analytic
//!   geometry to DIRECT unchanged, NURBS-encoded planes, spheres, cylinders, cones, tori, lines
//!   and circles recognised within a tolerance with the measured deviation, everything else
//!   `NotRecognised` (`GEO.CAD.NOMINAL.RECOG`).
//!
//! Merging (`MERGE`) and the command (`CMD`) are other leaves.

pub mod direct;
pub mod recog;
pub mod types;

pub use direct::{map_edge, map_face, map_vertex, DirectError};
pub use recog::{
    curve_resolution_floor_m, recognise_edge, recognise_face, recognise_face_with, resolution_floor_m,
    CandidateOutcome, CandidateResult, NotBuilt, NotRecognised, RecogError, RecogParams, Recognised, Recognition,
    SampleCounts, DEFAULT_GRID, DEFAULT_RECOG_TOL_M, GRID_MAX, GRID_MIN, MAX_BOUNDARY_EDGES, SAMPLES_PER_EDGE,
};
pub use types::{DirectResult, Extent, Material, Method, NominalElement, NominalKind, NominalParams, UnsupportedKind};
