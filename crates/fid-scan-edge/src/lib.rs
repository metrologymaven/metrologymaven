//! Scan edge analysis of Metrology Maven (spec node `SCAN.EDGE`). Pure Rust, `f64` metres, no
//! I/O, no `unsafe`; kernel graph, KNP-1 (no third-party dependencies).
//!
//! Implemented leaves:
//!
//! * `SCAN.EDGE.EST.EFIX`: the synthetic edge fixture generator and the named fixture set, in
//!   [`testkit`] behind the `testkit` feature (test support only; never enabled in a release
//!   build).
//!
//! * `SCAN.EDGE.NOMEDGE`: [`nominal::stations`], the nominal edge chain of CAD boundary edges
//!   on one face (or a constructed curve on its face) and its stations at a stated arc-length
//!   spacing, each with the orthonormal frame (tangent, outward face normal, outward in-surface
//!   binormal) on exact curve and surface evaluation.
//!
//! * `SCAN.EDGE.MESHBND`: [`extract::extract_edge`], the edge extraction interface (the
//!   [`extract::EdgeMethod`] trait and a sorted method registry) returning one hit per station,
//!   and the method `mesh_free_boundary`: the crossing of each station's normal plane with the
//!   nearest free boundary edge of a mesh within a search distance, else `NO_MATCH`.
//!
//! * `SCAN.EDGE.EST.SILH`: [`est::silh`], the edge method `projected_silhouette` (D-028
//!   option C): the outermost point of the actual mesh's exact cut, or of the cloud samples in a
//!   slab, in each station's normal plane within the search distance.
//!
//! * `SCAN.EDGE.EST.TANG`: [`est::tang`], the edge method `tangency_break` (D-028 option A):
//!   where the measured normals of the samples in each station's slab, ordered outward, first
//!   depart from the nominal normal by more than a threshold angle for a stated number of
//!   consecutive samples, interpolated to the threshold and projected onto the station plane.
//!
//! * `SCAN.EDGE.EST.DEFS`: [`est::defaults`], the method per data kind when none is named.
//!
//! * `SCAN.EDGE.EDEV`: [`dev::deviations`], trim and normal deviation at the stations.

pub mod dev;
pub mod est;
pub mod extract;
pub mod nominal;
#[cfg(feature = "testkit")]
pub mod testkit;

pub use est::silh::{ProjectedSilhouette, SilhouettePoint, PROJECTED_SILHOUETTE};
pub use est::tang::{TangencyBreak, TangencyPoint, TANGENCY_BREAK};
pub use extract::{
    extract_edge, ActualView, EdgeHit, EdgeMethod, ExtractError, HitStatus, MethodParams, MESH_FREE_BOUNDARY,
};
pub use nominal::{
    stations, CadResolver, ChainPiece, EdgeError, FootFault, MaterialSide, NominalEdge, NominalStations, Station,
};
