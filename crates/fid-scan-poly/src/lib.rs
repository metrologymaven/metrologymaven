//! Cloud polygonization kernel of Metrology Maven (`SCAN.POLY.SURF`). Pure Rust, `f64`
//! metres, no I/O, no `unsafe`; kernel layer, KNP-1.
//!
//! Implemented leaves:
//!
//! - `SCAN.POLY.SURF.PREP`, the vertex set the reconstructor triangulates: one measured
//!   representative per grid cell and, when smoothing is on, a bounded move of each
//!   representative onto its local least-squares plane (see [`prep`]).
//! - `SCAN.POLY.SURF.FAN`, the first half of the reconstruction: each vertex's fan of
//!   triangles from the exact Delaunay triangulation of its own neighbourhood on its tangent
//!   plane, with no edge as long as the maximum gap (see [`fan`]).
//! - `SCAN.POLY.SURF.STITCH`, the second half: triangles the fans of their vertices agree on,
//!   at most two per edge, wound by the vertex normals, as one indexed mesh; and
//!   [`reconstruct_in_memory`], PREP then FAN then STITCH (see [`stitch`]).
//! - `SCAN.POLY.MULTI.OVLP`, the first step of multi-scan meshing: for every point of every
//!   registered scan, the other scans that measured the same surface within an overlap
//!   distance, with normals facing the same way (see [`multi::overlap`]).
//! - `SCAN.POLY.MULTI.REDUCE`, the second step: which scan's points stand for the surface in
//!   each region the scans share (see [`multi::reduce`]).

pub mod fan;
pub mod multi;
pub mod prep;
pub mod stitch;

pub use fan::{fans, Fan, FanStatus, EDGE_MARGIN, FLUSH, MAX_GAP, MAX_NEIGHBOURS, MIN_GAP, NORMAL_COS};
pub use multi::overlap::{
    detect_overlap, MatchRule, MemoryScan, OverlapMap, OverlapSets, PairCount, PointStatus, ScanOverlap, ScanPoint,
    ScanSummary, ScanView, MAX_BITSET_SCANS, MAX_D, MIN_D, OVERLAP_NORMAL_COS,
};
pub use prep::{
    prepare, PolyError, PrepParams, PrepVertex, VertexSet, VertexStatus, CLAMP_FACTOR, DEFAULT_EDGE_ANGLE_RAD,
    MAX_CELL_INDEX, MAX_H, MAX_THREADS, MIN_NEIGHBOURS, PLANE_RANK_TOL,
};
pub use stitch::{
    reconstruct_in_memory, stitch, ReconParams, RejectReason, Rejected, StitchReport, Stitched, UnusedVertex,
};

pub mod ooc;
