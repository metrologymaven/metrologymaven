//! Controlled, watertight tessellation of CAD bodies (spec node `GEO.CAD.TESS`).
//!
//! - [`edge`]: [`tessellate_edges`], every edge sampled once under the chordal and angular
//!   tolerances, one shared vertex index per body vertex and per interior edge sample, and the
//!   samples mapped into each coedge's face chart (`GEO.CAD.TESS.EDGE`).
//!
//! - [`face`]: [`mesh_face`], one trimmed face meshed in its parameter chart by a constrained
//!   Delaunay triangulation of the shared edge samples and curvature-spaced interior seeds,
//!   with exact predicates ([`predicates`]) and checked boundary conformity, centroids and
//!   orientation (`GEO.CAD.TESS.FACE`).
//!
//! Refinement (`GEO.CAD.TESS.REFINE`), the body driver (`GEO.CAD.TESS.BODY`) and the commands
//! (`GEO.CAD.TESS.CMD`) are other leaves.

mod cut;
pub mod edge;
pub mod face;
pub mod predicates;

pub use edge::{
    sample_curve, tessellate_edges, CoedgeUv, CurveSamples, EdgeReport, EdgeSamples, EdgeTess, EdgeTessError,
    EdgeTessParams, SampleError, UvError, DEFAULT_MAX_SAMPLES, MAX_DEPTH, ON_CURVE_TOL_M,
};
pub use face::{
    mesh_face, FaceChecks, FaceFailReason, FaceFailed, FaceMesh, FaceMeshParams, FaceNote, SeedReport, VertexRef,
    CURVATURE_GRID, DEFAULT_MAX_SEEDS, DEFAULT_MAX_WORK, JOIN_REL, MAX_SEEDS_LIMIT, MAX_WORK_LIMIT, ORIENT_MARGIN,
    REG_PER_CELL, SEED_CLEARANCE,
};
