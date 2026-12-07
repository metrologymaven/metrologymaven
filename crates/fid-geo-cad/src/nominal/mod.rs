//! Nominal elements from CAD faces, edges and vertices (spec node `GEO.CAD.NOMINAL`).
//!
//! - [`types`]: [`NominalElement`], [`NominalKind`], [`NominalParams`], [`Extent`],
//!   [`Material`], [`Method`] and [`DirectResult`] (`GEO.CAD.NOMINAL.DIRECT`).
//! - [`direct`]: [`map_face`], [`map_edge`] and [`map_vertex`], analytic geometry copied
//!   exactly, never approximated (`GEO.CAD.NOMINAL.DIRECT`).
//! - [`recog`]: [`recognise_face`], [`recognise_edge`] and [`Recogniser`], NURBS-encoded planes,
//!   spheres, cylinders, cones, tori, lines and circles recognised within a tolerance on a stated
//!   sample set, analytic geometry passed to DIRECT (`GEO.CAD.NOMINAL.RECOG`).
//! - [`merge`]: [`propose_merges`], elements that describe one primitive within a length and
//!   an angle tolerance grouped and proposed as one merged element (`GEO.CAD.NOMINAL.MERGE`).
//!
//! The command (`CMD`) is another leaf.

pub mod direct;
pub mod merge;
pub mod recog;
pub mod types;

pub use direct::{map_edge, map_face, map_vertex, DirectError};
pub use merge::{
    propose_merges, GroupTie, MemberCheck, MergeError, MergeParams, MergeProposal, MergeReport, ABS_FLOOR,
    MAX_PAIR_TESTS, MERGE_ANG_TOL_RAD, MERGE_LEN_TOL_M, REL_FLOOR,
};
pub use recog::{
    recognise_edge, recognise_face, CandidateTrial, RecogError, RecogParams, RecogReport, Recogniser, Recognition,
    SampleRef, Skip, TieNote, Trial, TubeChoice, DEFAULT_GRID, EDGE_SAMPLES, MAX_GRID, MIN_GRID, RECOG_TOL_M,
    SAMPLE_BAND_M,
};
pub use types::{DirectResult, Extent, Material, Method, NominalElement, NominalKind, NominalParams, UnsupportedKind};
