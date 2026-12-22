//! CAD boundary representation for Metrology Maven (spec node `GEO.CAD`). Pure Rust, no I/O,
//! no `unsafe`; kernel graph, KNP-1 (no third-party dependencies, no FMA, no `f64::min` or
//! `f64::max`, no hash containers, NaN is always an error).
//!
//! Implemented leaf: `GEO.CAD.TOPO.MODEL` (see [`topo`]): the B-rep arena of bodies, shells,
//! faces, loops, coedges, edges and vertices over GEO.NURBS curve and surface definitions,
//! typed stable IDs, the [`BodyBuilder`] importers call, and the canonical binary encoding v1
//! with its SHA-256 [`body_digest`].
//!
//! Implemented leaf: `GEO.CAD.TOPO.ADJ` (see [`topo::adj`]): [`Adjacency`], "what touches
//! what" on a built body, every answer in ascending `TopologyId` order.
//!
//! Implemented leaf: `GEO.CAD.TOPO.PCURVE` (see [`topo::pcurve`]): [`derive_pcurves`], the
//! imported or derived trimming curve of every coedge, with its measured 3-D deviation, and
//! the per-face parameter chart that unwraps loops on periodic surfaces.
//!
//! Implemented leaf: `GEO.CAD.TOPO.TRIM` (see [`topo::trim`]): [`TrimIndex`] and
//! [`classify_uv`], whether a parameter lies inside, outside or on the boundary of a trimmed
//! face, with exact crossing decisions and a boundary band stated in metres.
//!
//! Implemented leaf: `GEO.CAD.ASSY.MODEL` (see [`assy::model`]): [`Instance`], one placed
//! occurrence of a definition body with its frame and [`InstancePath`]; per-instance
//! [`InstanceEntityId`]s for faces, edges and vertices (UUIDv5 over the path and the
//! definition entity's ID); the sorted two-way [`InstanceIndex`]; and [`InstanceView`], the
//! definition geometry plus the instance frame, never a transformed copy.
//!
//! Implemented leaf: `GEO.CAD.ASSY.FLAT` (see [`assy::flat`]): [`flatten`], an assembly tree
//! turned into a [`FlattenPlan`] with one placed instance and one frame per path from the root
//! to a body occurrence, the placements composed along the path in a pinned order, and every
//! composed placement that is not rigid or a uniform similarity rejected with its reason
//! ([`classify_placement`]).
//!
//! Implemented leaf: `GEO.CAD.TOPO.VALID` (see [`topo::valid`]): [`validate`], every defect
//! of a built body (open or self-intersecting loops, dangling and non-manifold edges,
//! inconsistent orientation, edge curves off their surfaces, pcurve disagreement, PCURVE
//! failures and doubly periodic windings) by kind and entity ID, without changing the body.
//!
//! Implemented leaf: `GEO.CAD.TESS.EDGE` (see [`tess::edge`]): [`tessellate_edges`], every edge
//! sampled once under chordal and angular tolerances by fixed left-to-right bisection, one
//! shared mesh vertex per body vertex and interior sample, the samples in every coedge's face
//! chart, and the per-edge surface gap.
//!
//! Partly implemented leaf: `GEO.CAD.TESS.FACE` (see [`tess::face`]): [`mesh_face`], one
//! trimmed face meshed in its parameter chart by a constrained Delaunay triangulation of the
//! shared edge samples and curvature-spaced interior seeds with exact predicates, every
//! boundary segment kept, holes left empty, centroids checked Inside and triangles oriented by
//! the face sense; a face that cannot be meshed is a typed `FaceFailed` (faces GEO.CAD.TOPO.TRIM
//! cannot decide, such as a seamed torus, among them).
//!
//! Implemented leaf: `GEO.CAD.NOMINAL.DIRECT` (see [`nominal`]): [`map_face`], [`map_edge`]
//! and [`map_vertex`], typed [`NominalElement`]s whose placement and sizes are copied
//! bit-identically from analytic faces, edges and vertices, with the material side from the
//! face sense and extents from the boundary in closed form; NURBS gives `NotAnalytic` and an
//! ellipse `UnsupportedKind`, never an approximation.
//!
//! Implemented leaf: `GEO.CAD.NOMINAL.RECOG` (see [`nominal::recog`]): [`recognise_face`] and
//! [`recognise_edge`], NURBS faces and edges recognised as planes, spheres, cylinders, cones,
//! tori, lines or circles when every sample of a fixed grid (and 33 per boundary edge) lies
//! within the tolerance of a candidate built from the centre sample's curvature, tried in a fixed
//! order; otherwise a typed `NotRecognised` with the best deviation, never an approximate
//! primitive. Analytic geometry returns DIRECT's result unchanged.
//!
//! Implemented leaf: `GEO.CAD.NOMINAL.MERGE` (see [`nominal::merge`]): [`propose_merges`],
//! elements of one kind and material side whose placements and sizes agree within a length and an
//! angle tolerance grouped greedily in ascending source ID, each group of two or more proposed as
//! one element with the lowest-ID member's parameters, the hull of the extents, every source and an
//! upper bound on the distance from every source to those parameters;
//! independent of input order, every tie and measure reported, nothing applied.
//!
//! The commands (`GEO.CAD.TOPO.CMD`) are another leaf.

pub mod assy;
pub mod nominal;
pub mod tess;
pub mod topo;

pub use assy::{
    classify_placement, flatten, flatten_with, AsmNode, AssemblyTree, AssyModelError, BodyId, EmptyReason, FlatError,
    FlattenLimits, FlattenPlan, FrameParent, FrameSpec, Instance, InstanceEntityId, InstanceId, InstanceIndex,
    InstanceIx, InstancePath, InstanceView, Occurrence, Placement, PlacementError, PlacementReason, Rejected,
    ASSY_NAMESPACE, MAX_INSTANCE_ENTITIES, MAX_PATH_DEPTH,
};
pub use nominal::{
    map_edge, map_face, map_vertex, propose_merges, recognise_edge, recognise_face, CandidateTrial, DirectError,
    DirectResult, Extent, GroupTie, Material, MemberCheck, MergeError, MergeParams, MergeProposal, MergeReport, Method,
    NominalElement, NominalKind, NominalParams, RecogError, RecogParams, RecogReport, Recogniser, Recognition,
    SampleRef, Skip, TieNote, Trial, TubeChoice, UnsupportedKind,
};
pub use tess::{
    mesh_face, refine_face, sample_curve, tessellate, tessellate_edges, CoedgeUv, CurveSamples, EdgeReport,
    EdgeSamples, EdgeTess, EdgeTessError, EdgeTessParams, FaceChecks, FaceFailReason, FaceFailed, FaceIssue, FaceMesh,
    FaceMeshParams, FaceNote, FaceProblem, FaceTolerance, RefineParams, RefineReport, SampleError, SeedReport,
    TessError, TessTolerance, Tessellation, ToleranceCause, UvError, VertexRef,
};
pub use topo::{
    body_digest, classify_uv, decode, derive_coedge, derive_pcurves, encode, pcurve_disagreement, AdjError, Adjacency,
    Body, BodyBuilder, Coedge, CoedgeIx, Curve2, CurveDef, CurveParams, DecodeError, DisagreementError, Edge, EdgeIx,
    EntityIx, EntityKind, Face, FaceChart, FaceIx, FailReason, Frame, GeomError, IndexPath, InversionFault, Label,
    Loop, LoopIx, PairingFault, PcurveError, Pcurves, Sense, Shell, ShellIx, SurfaceDef, SurfaceParams, TopoBuildError,
    TopologyId, TrimClass, TrimCurve, TrimError, TrimIndex, TrimSeg, Undecidable, Vertex, VertexIx, DEFAULT_TOL_M,
};
pub use topo::{
    validate, validate_until, Defect, DefectKind, Unchecked, ValidError, ValidationReport, DEFAULT_VALID_TOL_M,
};
