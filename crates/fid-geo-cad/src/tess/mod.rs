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
//! - [`refine`]: [`refine_face`], points of the exact surface inserted into a face mesh until every
//!   triangle meets a chordal and an angular tolerance, without touching the shared boundary
//!   (`GEO.CAD.TESS.REFINE`).
//!
//! - [`body`]: [`tessellate`], every face of a body in one mesh that is closed where the body is, with
//!   the face of each triangle and a list of the faces that are missing (`GEO.CAD.TESS.BODY`).
//!
//! The commands (`GEO.CAD.TESS.CMD`) are another leaf.

pub mod body;
mod cut;
pub mod edge;
pub mod face;
mod hull;
pub mod predicates;
pub mod refine;
mod span;

pub use body::{
    tessellate, FaceIssue, FaceProblem, TessError, TessTolerance, Tessellation, ANGULAR_RANGE_RAD, CHORDAL_RANGE_M,
    EDGE_SHARE, FINER, MAX_TRIS_BODY,
};
pub use edge::{
    sample_curve, tessellate_edges, CoedgeUv, CurveSamples, EdgeReport, EdgeSamples, EdgeTess, EdgeTessError,
    EdgeTessParams, SampleError, UvError, DEFAULT_MAX_SAMPLES, ELLIPSE_TURN, MAX_DEPTH, ON_CURVE_TOL_M,
};
pub use face::{
    mesh_face, FaceChecks, FaceFailReason, FaceFailed, FaceMesh, FaceMeshParams, FaceNote, SeedReport, VertexRef,
    CURVATURE_GRID, DEFAULT_MAX_SEEDS, DEFAULT_MAX_WORK, JOIN_REL, LOOPS_PER_WORK, MAX_SEEDS_LIMIT, MAX_WORK_LIMIT,
    ORIENT_MARGIN, REG_LEAST, REG_PER_CELL, SEED_CLEARANCE,
};
pub use refine::{
    refine_face, FaceTolerance, RefineParams, RefineReport, ToleranceCause, DEFAULT_MAX_TRIS_FACE, PATTERN, SHORTEST,
};
