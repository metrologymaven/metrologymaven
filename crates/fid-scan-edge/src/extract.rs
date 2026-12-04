//! Edge extraction interface and the mesh free-boundary method (spec node `SCAN.EDGE.MESHBND`).
//!
//! [`extract_edge`] answers "where is the actual edge at this station" for every [`Station`] of
//! a nominal edge (`SCAN.EDGE.NOMEDGE`): it looks the method up by ID in a sorted static
//! registry, runs it, and returns exactly one [`EdgeHit`] per station, in station order, each
//! holding either an actual edge point (status [`HitStatus::Valid`]) or no point (status
//! [`HitStatus::NoMatch`], with its [`NoMatchReason`]), together with the method ID and the
//! [`MethodParams`] it ran with (REQ-001). Further methods (`SCAN.EDGE.EST`) implement
//! [`EdgeMethod`] and join the registry: `projected_silhouette` ([`crate::est::silh`],
//! `SCAN.EDGE.EST.SILH`) reports its points as [`HitOutcome::Silhouette`], `tangency_break`
//! ([`crate::est::tang`], `SCAN.EDGE.EST.TANG`) as [`HitOutcome::Tangency`].
//!
//! # Method `mesh_free_boundary` (REQ-002, REQ-003)
//!
//! * **Free boundary edges** follow the `SCAN.POLY.QUAL` / `GEO.TYPES.MESH` definitions: a
//!   triangle with a repeated vertex index takes no part; the edges are the undirected vertex
//!   pairs `(lo, hi)`, `lo < hi`, of the other triangles; a free boundary edge is used by exactly
//!   one triangle (duplicate triangles count separately). The **edge index** is the position in
//!   ascending `(lo, hi)` order ([`free_boundary_edges`]); it depends on the vertex numbering only.
//! * **Candidates**: the boundary edges whose bounding box is within the search distance `s` of
//!   the station point `p`, from a `GEO.INDEX.BVH` sphere query over the segments (each indexed
//!   as the degenerate triangle `[a, b, b]`; the query is conservative, so no edge within `s` is
//!   missed), in ascending edge index.
//! * **Crossing** of a candidate segment `a b` with the station plane through `p` normal to the
//!   unit tangent `t` (the plane spanned by `n` and `b`): the side of each end, the sign of
//!   `t · (x - p)`, is decided **exactly** ([`plane_side`]). Both ends on the plane: the segment
//!   lies in the plane ([`Crossing::InPlane`]) and the crossing is its point nearest `p`. One end
//!   on the plane: that end ([`Crossing::AtVertex`]). Ends on opposite sides
//!   ([`Crossing::Interior`]): `a + l (b - a)` with `l = |da| / (|da| + |db|)` from the rounded
//!   signed distances `da = t · (a - p)`, `db = t · (b - p)`; if both round to zero (ends within
//!   underflow of the plane) the point of the segment nearest `p` is used instead. Ends on the
//!   same side: no crossing.
//! * **Choice**: the crossing nearest `p` whose distance `|x - p|` (`hypot` of `fid_num`) is at
//!   most `s` (inclusive); ties of exactly equal distance go to the lowest edge index, and the
//!   number of tied crossings, and how many of them are a different point, are reported
//!   ([`EdgePoint::tied`], [`EdgePoint::tied_distinct`]); two edges meeting at a vertex on the
//!   plane always tie at that vertex.
//! * **`NO_MATCH`**: [`NoMatchReason::NoFreeBoundary`] when the mesh has no free boundary edge
//!   at all (non-manifold meshes are refused before, so every edge of a usable triangle is then
//!   shared by exactly two triangles; orientation is not checked), else
//!   [`NoMatchReason::NoCrossingWithinSearch`] with the number of crossings found beyond `s`.
//!
//! The hit points are in the actual mesh's frame ([`ActualView::frame`]); the caller brings the
//! stations and the actual data into one frame (alignment is `SCAN.EDGE.EDEV`'s input).
//!
//! # Refusals (fail closed)
//!
//! Every refusal is an [`ExtractError`] with a stable code; nothing is skipped silently. In
//! order: an unregistered method ID (`scan.edge.unknown_method`; IDs are compared byte for byte,
//! so a BOM or control character never matches); no stations (`scan.edge.no_stations`); for
//! `mesh_free_boundary` a point cloud (`scan.edge.unsupported_actual`: a cloud has no boundary),
//! any parameter besides the search distance (`scan.edge.unsupported_param`), a mesh without a
//! single triangle of three distinct vertices (`scan.edge.empty_actual`), a mesh with an edge
//! shared by three or more triangles (`scan.edge.nonmanifold_actual`, with the count: its free
//! boundary is not a well-defined edge, and treating its other edges as closed would hide the
//! defect) and coordinates beyond `GEO.INDEX`'s `2^500` m (`scan.edge.index`). [`MethodParams`] refuses a search distance that
//! is not finite and in `(0, 2^500]` (`scan.edge.bad_search`) and malformed, reserved,
//! non-finite, duplicate or too many named parameters (`scan.edge.bad_param`).
//!
//! # Bounds
//!
//! Preparation, once per call, takes `O(T log T)` time and `O(T)` memory in the triangle count
//! (one sort of the half-edges, one BVH build over at most `GEO.INDEX`'s `MAX_TRIANGLES` free
//! edges, else `scan.edge.index`), with every working allocation fallible
//! (`scan.edge.allocation_failed`). Each station then tests at most
//! [`MAX_CANDIDATES_PER_STATION`] candidates, a provisional engineering bound [unverified]:
//! a station with more candidates within `s` is refused (`scan.edge.work_budget`) before any is
//! tested, so a search distance that makes every edge a candidate of every station cannot make
//! the call quadratic, and whether a station is refused never depends on how the caller splits
//! the stations into calls. No recursion, no unbounded loop.
//!
//! # Determinism (REQ-004, D0, KNP-1)
//!
//! IEEE 754 binary64 `+ - * /` one operation at a time (no FMA), `hypot` from `fid_num::f`,
//! integer arithmetic for the exact side test, comparisons in total order, no hash containers,
//! no threads: the hits are a pure function of the inputs, bit-identical on every platform and
//! however the caller splits the stations across threads.

use core::cmp::Ordering;
use core::fmt;

use fid_geo_index::{BvhError, PointIndexError, PrimitiveBvh, COORD_LIMIT};
use fid_geo_types::{FrameRef, Mesh, PointCloud};
use fid_num::f::{hypot, total_cmp};
use fid_types::Determinism;

use crate::est::silh::{ProjectedSilhouette, SilhouettePoint};
use crate::est::tang::{TangencyBreak, TangencyPoint};
use crate::nominal::Station;

/// The method ID of the mesh free-boundary method.
pub const MESH_FREE_BOUNDARY: &str = "mesh_free_boundary";

/// Most candidates one station may test; a station with more is refused
/// (`scan.edge.work_budget`). A provisional engineering bound [unverified]: about 2000 boundary
/// edges per side within the search distance, far above a 3 mm search over 0.1 mm boundary
/// edges, and per station, so the refusal does not depend on how the stations are split.
pub const MAX_CANDIDATES_PER_STATION: u64 = 4096;

/// Most named parameters besides the search distance.
pub const MAX_PARAMS: usize = 32;

/// Longest parameter name, bytes.
pub const MAX_PARAM_NAME_BYTES: usize = 64;

/// Longest echo of a refused method ID or parameter name in an error, characters.
const MAX_ECHO_CHARS: usize = 64;

/// The actual data an edge method reads.
#[derive(Debug, Clone, Copy)]
pub enum ActualView<'a> {
    /// A triangle mesh.
    Mesh(&'a Mesh),
    /// A point cloud.
    Cloud(&'a PointCloud),
}

impl ActualView<'_> {
    /// The frame the actual coordinates, and so the hit points, are in.
    pub fn frame(&self) -> FrameRef {
        match self {
            ActualView::Mesh(m) => m.frame(),
            ActualView::Cloud(c) => c.frame(),
        }
    }

    /// `"mesh"` or `"cloud"`.
    pub fn kind(&self) -> &'static str {
        match self {
            ActualView::Mesh(_) => "mesh",
            ActualView::Cloud(_) => "cloud",
        }
    }
}

/// Why a named parameter was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamFault {
    /// The name is empty, longer than [`MAX_PARAM_NAME_BYTES`] or not `[a-z][a-z0-9_]*`.
    Name,
    /// The name is `search`, which [`MethodParams::new`] sets.
    Reserved,
    /// The value is not finite.
    Value,
    /// The name is already set.
    Duplicate,
    /// More than [`MAX_PARAMS`] parameters.
    TooMany,
}

impl ParamFault {
    /// Stable lower-case name.
    pub fn as_str(self) -> &'static str {
        match self {
            ParamFault::Name => "name",
            ParamFault::Reserved => "reserved",
            ParamFault::Value => "value",
            ParamFault::Duplicate => "duplicate",
            ParamFault::TooMany => "too_many",
        }
    }
}

/// The parameters of one extraction: the search distance `s` (metres) and, for methods that
/// take them, further named numeric parameters in ascending name order. Validated on
/// construction; a method refuses any parameter it cannot apply.
#[derive(Debug, Clone, PartialEq)]
pub struct MethodParams {
    search: f64,
    extra: Vec<(String, f64)>,
}

impl MethodParams {
    /// Parameters with search distance `search_m`, which must be finite and in `(0, 2^500]`.
    pub fn new(search_m: f64) -> Result<MethodParams, ExtractError> {
        let ok = search_m.is_finite() && search_m > 0.0 && search_m <= COORD_LIMIT;
        if !ok {
            return Err(ExtractError::BadSearch { search: search_m });
        }
        Ok(MethodParams { search: search_m, extra: Vec::new() })
    }

    /// Adds the named parameter `name = value`.
    pub fn with_param(mut self, name: &str, value: f64) -> Result<MethodParams, ExtractError> {
        let refuse = |fault| ExtractError::BadParam { name: echo(name), fault };
        if self.extra.len() >= MAX_PARAMS {
            return Err(refuse(ParamFault::TooMany));
        }
        if !valid_name(name) {
            return Err(refuse(ParamFault::Name));
        }
        if name == "search" {
            return Err(refuse(ParamFault::Reserved));
        }
        if !value.is_finite() {
            return Err(refuse(ParamFault::Value));
        }
        match self.extra.binary_search_by(|(n, _)| n.as_str().cmp(name)) {
            Ok(_) => Err(refuse(ParamFault::Duplicate)),
            Err(at) => {
                self.extra.try_reserve(1).map_err(|_| ExtractError::AllocationFailed { bytes: 64 })?;
                self.extra.insert(at, (name.to_string(), value));
                Ok(self)
            }
        }
    }

    /// The search distance `s`, metres.
    pub fn search(&self) -> f64 {
        self.search
    }

    /// The named parameters, ascending by name.
    pub fn named(&self) -> &[(String, f64)] {
        &self.extra
    }

    /// The value of the named parameter `name`, if set.
    pub fn get(&self, name: &str) -> Option<f64> {
        self.extra.binary_search_by(|(n, _)| n.as_str().cmp(name)).ok().and_then(|i| self.extra.get(i)).map(|p| p.1)
    }
}

fn valid_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    match bytes.split_first() {
        None => false,
        Some((first, rest)) => {
            bytes.len() <= MAX_PARAM_NAME_BYTES
                && first.is_ascii_lowercase()
                && rest.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
        }
    }
}

/// A refused identifier as printable ASCII: at most [`MAX_ECHO_CHARS`] characters, each
/// escaped with `char::escape_default` (so a BOM or control character shows as `\u{..}`).
fn echo(s: &str) -> String {
    let mut out: String = s.chars().take(MAX_ECHO_CHARS).flat_map(char::escape_default).collect();
    if s.chars().nth(MAX_ECHO_CHARS).is_some() {
        out.push_str("...");
    }
    out
}

/// Whether a station has an actual edge point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitStatus {
    /// An actual edge point was found.
    Valid,
    /// No actual edge point within the search distance; no value is reported.
    NoMatch,
}

impl HitStatus {
    /// `"VALID"` or `"NO_MATCH"`.
    pub fn as_str(self) -> &'static str {
        match self {
            HitStatus::Valid => "VALID",
            HitStatus::NoMatch => "NO_MATCH",
        }
    }
}

/// How the chosen boundary segment meets the station plane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Crossing {
    /// The segment's ends lie on opposite sides of the plane.
    Interior,
    /// Exactly one end lies on the plane; the crossing is that end.
    AtVertex,
    /// Both ends lie on the plane; the crossing is the segment's point nearest the station.
    InPlane,
}

impl Crossing {
    /// `"interior"`, `"at_vertex"` or `"in_plane"`.
    pub fn as_str(self) -> &'static str {
        match self {
            Crossing::Interior => "interior",
            Crossing::AtVertex => "at_vertex",
            Crossing::InPlane => "in_plane",
        }
    }
}

/// A free boundary edge of a mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundaryEdge {
    index: u64,
    vertices: [u64; 2],
    triangle: u64,
}

impl BoundaryEdge {
    /// Position in ascending `(lo, hi)` order of the free boundary edges.
    pub fn index(&self) -> u64 {
        self.index
    }
    /// The vertex indexes `[lo, hi]`, `lo < hi`.
    pub fn vertices(&self) -> [u64; 2] {
        self.vertices
    }
    /// The one triangle that uses the edge.
    pub fn triangle(&self) -> u64 {
        self.triangle
    }
}

/// An actual edge point.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgePoint {
    point: [f64; 3],
    distance: f64,
    edge: BoundaryEdge,
    crossing: Crossing,
    tied: u64,
    tied_distinct: u64,
}

impl EdgePoint {
    /// The point, in the actual data's frame.
    pub fn point(&self) -> [f64; 3] {
        self.point
    }
    /// Its distance from the station point, metres (at most the search distance).
    pub fn distance(&self) -> f64 {
        self.distance
    }
    /// The boundary edge it lies on (the lowest edge index among tied crossings).
    pub fn edge(&self) -> BoundaryEdge {
        self.edge
    }
    /// How that edge meets the station plane.
    pub fn crossing(&self) -> Crossing {
        self.crossing
    }
    /// Other crossings at exactly the same distance (decided for the lowest edge index).
    pub fn tied(&self) -> u64 {
        self.tied
    }
    /// How many of the tied crossings are a different point.
    pub fn tied_distinct(&self) -> u64 {
        self.tied_distinct
    }
}

/// Why a station has no actual edge point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoMatchReason {
    /// The mesh has no free boundary edge: every edge of its usable triangles is shared by
    /// exactly two triangles (non-manifold meshes are refused; orientation is not checked).
    NoFreeBoundary,
    /// No free boundary edge crosses the station plane within the search distance;
    /// `crossings_beyond` candidate edges cross it further away.
    NoCrossingWithinSearch {
        /// Crossings of candidate edges further than the search distance.
        crossings_beyond: u64,
    },
    /// `projected_silhouette` on a mesh: no candidate triangle meets the station plane within
    /// the search distance; `cut_beyond` candidate triangles meet it only further away.
    NoCutWithinSearch {
        /// Candidate triangles whose cut with the station plane lies wholly beyond the search.
        cut_beyond: u64,
    },
    /// `projected_silhouette` on a cloud: no sample within the search distance lies in the
    /// slab; `in_search` samples lie within the search distance but outside the slab.
    NoSampleInSlab {
        /// Samples within the search distance (all outside the slab).
        in_search: u64,
    },
    /// `tangency_break`: fewer than `needed` (`k + 1`) usable samples (within the search
    /// distance and the slab, with a normal); `no_normal` slab samples had no normal.
    TooFewSamples {
        /// Usable samples.
        usable: u64,
        /// `k + 1`.
        needed: u64,
        /// Slab samples skipped for want of a normal.
        no_normal: u64,
    },
    /// `tangency_break`: no run of `k` consecutive usable samples whose angle to `n` exceeds
    /// the threshold.
    NoTangencyBreak {
        /// Usable samples.
        usable: u64,
        /// Slab samples skipped for want of a normal.
        no_normal: u64,
    },
    /// `tangency_break`: the first run starts at the first usable sample, so there is no
    /// sample before it to interpolate from (the break lies before the data).
    BreakAtFirstSample {
        /// Usable samples.
        usable: u64,
        /// Slab samples skipped for want of a normal.
        no_normal: u64,
    },
}

impl NoMatchReason {
    /// Stable code: `"no_free_boundary"`, `"no_crossing_within_search"`,
    /// `"no_cut_within_search"`, `"no_sample_in_slab"`, `"too_few_samples"`,
    /// `"no_tangency_break"` or `"break_at_first_sample"`.
    pub fn code(&self) -> &'static str {
        match self {
            NoMatchReason::NoFreeBoundary => "no_free_boundary",
            NoMatchReason::NoCrossingWithinSearch { .. } => "no_crossing_within_search",
            NoMatchReason::NoCutWithinSearch { .. } => "no_cut_within_search",
            NoMatchReason::NoSampleInSlab { .. } => "no_sample_in_slab",
            NoMatchReason::TooFewSamples { .. } => "too_few_samples",
            NoMatchReason::NoTangencyBreak { .. } => "no_tangency_break",
            NoMatchReason::BreakAtFirstSample { .. } => "break_at_first_sample",
        }
    }
}

/// The result of one method at one station.
#[derive(Debug, Clone, PartialEq)]
pub enum HitOutcome {
    /// An actual edge point on a free boundary edge (`mesh_free_boundary`).
    Valid(EdgePoint),
    /// An actual edge point of the projected silhouette (`projected_silhouette`, status
    /// `VALID`).
    Silhouette(SilhouettePoint),
    /// An actual edge point of the tangency break (`tangency_break`, status `VALID`).
    Tangency(TangencyPoint),
    /// No point, and why.
    NoMatch(NoMatchReason),
}

/// The actual edge at one station (REQ-001).
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeHit {
    station: usize,
    outcome: HitOutcome,
    candidates: u64,
    method_id: &'static str,
    method_version: Option<&'static str>,
    params: MethodParams,
}

impl EdgeHit {
    /// Index of the station in the slice given to [`extract_edge`].
    pub fn station(&self) -> usize {
        self.station
    }
    /// `VALID` or `NO_MATCH`.
    pub fn status(&self) -> HitStatus {
        match self.outcome {
            HitOutcome::Valid(_) | HitOutcome::Silhouette(_) | HitOutcome::Tangency(_) => HitStatus::Valid,
            HitOutcome::NoMatch(_) => HitStatus::NoMatch,
        }
    }
    /// The actual edge point; `None` for `NO_MATCH`.
    pub fn point(&self) -> Option<[f64; 3]> {
        match &self.outcome {
            HitOutcome::Valid(p) => Some(p.point()),
            HitOutcome::Silhouette(p) => Some(p.point()),
            HitOutcome::Tangency(p) => Some(p.point()),
            HitOutcome::NoMatch(_) => None,
        }
    }
    /// The free-boundary point with how it was found; `None` for `NO_MATCH` and for other
    /// methods' points ([`EdgeHit::silhouette`]).
    pub fn edge_point(&self) -> Option<&EdgePoint> {
        match &self.outcome {
            HitOutcome::Valid(p) => Some(p),
            HitOutcome::Silhouette(_) | HitOutcome::Tangency(_) | HitOutcome::NoMatch(_) => None,
        }
    }
    /// Why there is no point; `None` for `VALID`.
    pub fn no_match(&self) -> Option<NoMatchReason> {
        match &self.outcome {
            HitOutcome::Valid(_) | HitOutcome::Silhouette(_) | HitOutcome::Tangency(_) => None,
            HitOutcome::NoMatch(r) => Some(*r),
        }
    }
    /// The outcome.
    pub fn outcome(&self) -> &HitOutcome {
        &self.outcome
    }
    /// Candidates the method tested at this station.
    pub fn candidates(&self) -> u64 {
        self.candidates
    }
    /// The method ID.
    pub fn method_id(&self) -> &'static str {
        self.method_id
    }
    /// The method version, for methods whose spec states one ([`EdgeMethod::VERSION`]).
    pub fn method_version(&self) -> Option<&'static str> {
        self.method_version
    }
    /// The projected-silhouette point; `None` for other methods and for `NO_MATCH`.
    pub fn silhouette(&self) -> Option<&SilhouettePoint> {
        match &self.outcome {
            HitOutcome::Silhouette(p) => Some(p),
            _ => None,
        }
    }
    /// The tangency-break point; `None` for other methods and for `NO_MATCH`.
    pub fn tangency(&self) -> Option<&TangencyPoint> {
        match &self.outcome {
            HitOutcome::Tangency(p) => Some(p),
            _ => None,
        }
    }
    /// The parameters the method ran with, including the defaults it applied
    /// ([`EdgeMethod::recorded_params`]).
    pub fn params(&self) -> &MethodParams {
        &self.params
    }
}

/// Why a method refused one of its own parameters ([`ExtractError::MethodParam`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MethodParamFault {
    /// The method needs the parameter for this kind of actual data and it was not given.
    Missing,
    /// The value is outside the method's range for it.
    OutOfRange,
}

impl MethodParamFault {
    /// Stable lower-case name: `"missing"` or `"out_of_range"`.
    pub fn as_str(self) -> &'static str {
        match self {
            MethodParamFault::Missing => "missing",
            MethodParamFault::OutOfRange => "out_of_range",
        }
    }

    fn describe(self) -> &'static str {
        match self {
            MethodParamFault::Missing => "is required and missing",
            MethodParamFault::OutOfRange => "is out of range",
        }
    }
}

/// Every refusal of [`extract_edge`] and [`MethodParams`]. Errors are values; nothing panics.
#[derive(Debug, Clone, PartialEq)]
pub enum ExtractError {
    /// No registered method has this ID (shown escaped and truncated).
    UnknownMethod { requested: String },
    /// The search distance is not finite and in `(0, 2^500]`.
    BadSearch { search: f64 },
    /// A named parameter was refused (name shown escaped and truncated).
    BadParam { name: String, fault: ParamFault },
    /// The method cannot apply this named parameter.
    UnsupportedParam { method: &'static str, name: String },
    /// A parameter the method needs is missing or outside its range.
    MethodParam { method: &'static str, name: &'static str, fault: MethodParamFault },
    /// The method does not work on this kind of actual data.
    UnsupportedActual { method: &'static str, actual: &'static str },
    /// The mesh has no triangle with three distinct vertices.
    EmptyActual,
    /// The mesh has `edges` edges shared by three or more triangles.
    NonmanifoldActual { edges: u64 },
    /// The mesh has `pairs` adjacent triangle pairs of opposite orientation (a method that
    /// reads face normals cannot use it).
    MisorientedActual { pairs: u64 },
    /// The method needs surface normals: a cloud without a normal channel, or a mesh none of
    /// whose triangles has a face normal.
    NormalsRequired { method: &'static str },
    /// No stations were given.
    NoStations,
    /// Station `station` has `candidates` candidates, more than `limit`
    /// ([`MAX_CANDIDATES_PER_STATION`]).
    WorkBudget { station: usize, candidates: u64, limit: u64 },
    /// The spatial index refused (at `station`, or while building when `None`).
    Index { station: Option<usize>, err: BvhError },
    /// The point index refused (at `station`, or while building when `None`).
    PointIndex { station: Option<usize>, err: PointIndexError },
    /// An intermediate value was not finite at `station`.
    NonFinite { station: usize },
    /// A working allocation failed.
    AllocationFailed { bytes: u64 },
    /// An internal invariant does not hold (unreachable for a validated mesh).
    Inconsistent,
}

impl ExtractError {
    /// Stable error code.
    pub fn code(&self) -> &'static str {
        match self {
            ExtractError::UnknownMethod { .. } => "scan.edge.unknown_method",
            ExtractError::BadSearch { .. } => "scan.edge.bad_search",
            ExtractError::BadParam { .. } => "scan.edge.bad_param",
            ExtractError::UnsupportedParam { .. } => "scan.edge.unsupported_param",
            ExtractError::MethodParam { .. } => "scan.edge.bad_parameter",
            ExtractError::UnsupportedActual { .. } => "scan.edge.unsupported_actual",
            ExtractError::EmptyActual => "scan.edge.empty_actual",
            ExtractError::NonmanifoldActual { .. } => "scan.edge.nonmanifold_actual",
            ExtractError::MisorientedActual { .. } => "scan.edge.misoriented_actual",
            ExtractError::NormalsRequired { .. } => "scan.edge.normals_required",
            ExtractError::NoStations => "scan.edge.no_stations",
            ExtractError::WorkBudget { .. } => "scan.edge.work_budget",
            ExtractError::Index { .. } | ExtractError::PointIndex { .. } => "scan.edge.index",
            ExtractError::NonFinite { .. } => "scan.edge.non_finite",
            ExtractError::AllocationFailed { .. } => "scan.edge.allocation_failed",
            ExtractError::Inconsistent => "scan.edge.inconsistent",
        }
    }
}

impl fmt::Display for ExtractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: ", self.code())?;
        match self {
            ExtractError::UnknownMethod { requested } => write!(f, "no edge method \"{requested}\""),
            ExtractError::BadSearch { search } => write!(f, "search distance {search:e} m is not finite in (0, 2^500]"),
            ExtractError::BadParam { name, fault } => write!(f, "parameter \"{name}\" refused ({})", fault.as_str()),
            ExtractError::UnsupportedParam { method, name } => {
                write!(f, "method {method} cannot apply parameter \"{name}\"")
            }
            ExtractError::MethodParam { method, name, fault } => {
                write!(f, "method {method}: parameter \"{name}\" {}", fault.describe())
            }
            ExtractError::UnsupportedActual { method, actual } => write!(f, "method {method} does not read a {actual}"),
            ExtractError::EmptyActual => write!(f, "the mesh has no triangle with three distinct vertices"),
            ExtractError::NoStations => write!(f, "no stations given"),
            ExtractError::NonmanifoldActual { edges } => {
                write!(f, "the mesh has {edges} edges shared by three or more triangles")
            }
            ExtractError::MisorientedActual { pairs } => {
                write!(f, "the mesh has {pairs} adjacent triangle pairs of opposite orientation")
            }
            ExtractError::NormalsRequired { method } => write!(f, "method {method} needs surface normals"),
            ExtractError::WorkBudget { station, candidates, limit } => {
                write!(f, "station {station} has {candidates} candidates, more than the limit {limit}")
            }
            ExtractError::Index { station: Some(s), err } => write!(f, "spatial index at station {s}: {err}"),
            ExtractError::Index { station: None, err } => write!(f, "building the spatial index: {err}"),
            ExtractError::PointIndex { station: Some(s), err } => write!(f, "point index at station {s}: {err}"),
            ExtractError::PointIndex { station: None, err } => write!(f, "building the point index: {err}"),
            ExtractError::NonFinite { station } => write!(f, "non-finite intermediate at station {station}"),
            ExtractError::AllocationFailed { bytes } => write!(f, "allocation of {bytes} bytes failed"),
            ExtractError::Inconsistent => write!(f, "internal invariant violated"),
        }
    }
}

impl core::error::Error for ExtractError {}

/// An edge extraction method. Implementations live in this crate and join the registry used
/// by [`extract_edge`].
pub trait EdgeMethod: Sized {
    /// The method ID.
    const ID: &'static str;
    /// The determinism class of the method (CONSTITUTION §4).
    const DETERMINISM: Determinism;
    /// The method version recorded with every hit, for methods whose spec states one.
    const VERSION: Option<&'static str> = None;
    /// Most candidates one station may test ([`MAX_CANDIDATES_PER_STATION`] unless the method
    /// states its own per-station bound).
    const MAX_CANDIDATES: u64 = MAX_CANDIDATES_PER_STATION;
    /// Reads the actual data and the parameters once, refusing what the method cannot apply.
    fn prepare(actual: &ActualView<'_>, params: &MethodParams) -> Result<Self, ExtractError>;
    /// The parameters recorded with every hit: `given` (the default), plus any defaults the
    /// method applied for parameters that were not given.
    fn recorded_params(&self, given: &MethodParams) -> Result<MethodParams, ExtractError> {
        Ok(given.clone())
    }
    /// The outcome at `station` (index `index`) and the number of candidates tested, at most
    /// [`EdgeMethod::MAX_CANDIDATES`] (a station with more is refused with
    /// [`ExtractError::WorkBudget`]).
    fn hit(&self, station: &Station, index: usize) -> Result<(HitOutcome, u64), ExtractError>;
}

type Runner = fn(&ActualView<'_>, &[Station], &MethodParams) -> Result<Vec<EdgeHit>, ExtractError>;

struct Entry {
    id: &'static str,
    determinism: Determinism,
    run: Runner,
}

/// The method registry, ascending by ID (byte order).
static METHODS: [Entry; 3] = [
    Entry { id: MeshFreeBoundary::ID, determinism: MeshFreeBoundary::DETERMINISM, run: run_method::<MeshFreeBoundary> },
    Entry {
        id: ProjectedSilhouette::ID,
        determinism: ProjectedSilhouette::DETERMINISM,
        run: run_method::<ProjectedSilhouette>,
    },
    Entry { id: TangencyBreak::ID, determinism: TangencyBreak::DETERMINISM, run: run_method::<TangencyBreak> },
];

fn lookup(id: &str) -> Option<&'static Entry> {
    METHODS.binary_search_by(|e| e.id.cmp(id)).ok().and_then(|i| METHODS.get(i))
}

/// The registered method IDs, in registry (ascending byte) order.
pub fn method_ids() -> impl Iterator<Item = &'static str> {
    METHODS.iter().map(|e| e.id)
}

/// The determinism class of a registered method; `None` for an unknown ID.
pub fn method_determinism(id: &str) -> Option<Determinism> {
    lookup(id).map(|e| e.determinism)
}

/// The actual edge at every station: one [`EdgeHit`] per station, in station order, from the
/// registered method `method_id` with `params` (module documentation).
pub fn extract_edge(
    actual: &ActualView<'_>,
    stations: &[Station],
    method_id: &str,
    params: &MethodParams,
) -> Result<Vec<EdgeHit>, ExtractError> {
    let entry = lookup(method_id).ok_or_else(|| ExtractError::UnknownMethod { requested: echo(method_id) })?;
    if stations.is_empty() {
        return Err(ExtractError::NoStations);
    }
    (entry.run)(actual, stations, params)
}

pub(crate) fn count_of(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

pub(crate) fn bytes_of<T>(n: usize) -> u64 {
    count_of(n).saturating_mul(count_of(core::mem::size_of::<T>()))
}

fn run_method<M: EdgeMethod>(
    actual: &ActualView<'_>,
    stations: &[Station],
    params: &MethodParams,
) -> Result<Vec<EdgeHit>, ExtractError> {
    let method = M::prepare(actual, params)?;
    let recorded = method.recorded_params(params)?;
    let mut hits = Vec::new();
    hits.try_reserve_exact(stations.len())
        .map_err(|_| ExtractError::AllocationFailed { bytes: bytes_of::<EdgeHit>(stations.len()) })?;
    for (index, station) in stations.iter().enumerate() {
        let (outcome, candidates) = method.hit(station, index)?;
        // A method bounds its own work before testing; this only fails closed if one did not.
        if candidates > M::MAX_CANDIDATES {
            return Err(ExtractError::WorkBudget { station: index, candidates, limit: M::MAX_CANDIDATES });
        }
        hits.push(EdgeHit {
            station: index,
            outcome,
            candidates,
            method_id: M::ID,
            method_version: M::VERSION,
            params: recorded.clone(),
        });
    }
    Ok(hits)
}

// ---------------------------------------------------------------- free boundary edges

/// The free boundary edges of `mesh` in edge-index order (module documentation). Refuses a
/// mesh without a triangle of three distinct vertices (`scan.edge.empty_actual`).
pub fn free_boundary_edges(mesh: &Mesh) -> Result<Vec<BoundaryEdge>, ExtractError> {
    let n = usize::try_from(mesh.triangle_count()).map_err(|_| ExtractError::AllocationFailed { bytes: u64::MAX })?;
    let halves_len = n.checked_mul(3).ok_or(ExtractError::AllocationFailed { bytes: u64::MAX })?;
    let mut halves: Vec<[u64; 3]> = Vec::new();
    halves
        .try_reserve_exact(halves_len)
        .map_err(|_| ExtractError::AllocationFailed { bytes: bytes_of::<[u64; 3]>(halves_len) })?;
    for (ti, tri) in mesh.triangles().enumerate() {
        let [a, b, c] = tri;
        if a == b || b == c || a == c {
            continue;
        }
        let ti = count_of(ti);
        for (u, v) in [(a, b), (b, c), (c, a)] {
            let (lo, hi) = if u < v { (u, v) } else { (v, u) };
            halves.push([lo, hi, ti]);
        }
    }
    if halves.is_empty() {
        return Err(ExtractError::EmptyActual);
    }
    // The keys are unique (a triangle of distinct vertices has three distinct edges), so the
    // unstable sort is fully determined.
    halves.sort_unstable();
    let same_edge = |x: &[u64; 3], y: &[u64; 3]| x[0] == y[0] && x[1] == y[1];
    let free = halves.chunk_by(same_edge).filter(|g| g.len() == 1).count();
    let mut out = Vec::new();
    out.try_reserve_exact(free)
        .map_err(|_| ExtractError::AllocationFailed { bytes: bytes_of::<BoundaryEdge>(free) })?;
    for g in halves.chunk_by(same_edge) {
        if let [h] = g {
            out.push(BoundaryEdge { index: count_of(out.len()), vertices: [h[0], h[1]], triangle: h[2] });
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- mesh_free_boundary

struct Segment {
    a: [f64; 3],
    b: [f64; 3],
    edge: BoundaryEdge,
}

/// The mesh free-boundary method (`mesh_free_boundary`, D0): see the module documentation.
pub struct MeshFreeBoundary {
    segments: Vec<Segment>,
    bvh: Option<PrimitiveBvh>,
    search: f64,
}

impl EdgeMethod for MeshFreeBoundary {
    const ID: &'static str = MESH_FREE_BOUNDARY;
    const DETERMINISM: Determinism = Determinism::D0;

    fn prepare(actual: &ActualView<'_>, params: &MethodParams) -> Result<Self, ExtractError> {
        let mesh = match actual {
            ActualView::Mesh(m) => *m,
            ActualView::Cloud(_) => {
                return Err(ExtractError::UnsupportedActual { method: Self::ID, actual: actual.kind() })
            }
        };
        if let Some((name, _)) = params.named().first() {
            return Err(ExtractError::UnsupportedParam { method: Self::ID, name: name.clone() });
        }
        let edges = free_boundary_edges(mesh)?;
        let nonmanifold = mesh.facts().nonmanifold_edges;
        if nonmanifold > 0 {
            return Err(ExtractError::NonmanifoldActual { edges: nonmanifold });
        }
        let mut segments = Vec::new();
        segments
            .try_reserve_exact(edges.len())
            .map_err(|_| ExtractError::AllocationFailed { bytes: bytes_of::<Segment>(edges.len()) })?;
        let mut corners: Vec<[[f64; 3]; 3]> = Vec::new();
        corners
            .try_reserve_exact(edges.len())
            .map_err(|_| ExtractError::AllocationFailed { bytes: bytes_of::<[[f64; 3]; 3]>(edges.len()) })?;
        let mut payload: Vec<u64> = Vec::new();
        payload
            .try_reserve_exact(edges.len())
            .map_err(|_| ExtractError::AllocationFailed { bytes: bytes_of::<u64>(edges.len()) })?;
        for edge in edges {
            let a = mesh.vertex(edge.vertices[0]).ok_or(ExtractError::Inconsistent)?;
            let b = mesh.vertex(edge.vertices[1]).ok_or(ExtractError::Inconsistent)?;
            corners.push([a, b, b]);
            payload.push(edge.index);
            segments.push(Segment { a, b, edge });
        }
        let bvh = if corners.is_empty() {
            None
        } else {
            let built = PrimitiveBvh::build_triangles(mesh.frame(), &corners, &payload, 1)
                .map_err(|err| ExtractError::Index { station: None, err })?;
            Some(built)
        };
        Ok(MeshFreeBoundary { segments, bvh, search: params.search() })
    }

    fn hit(&self, station: &Station, index: usize) -> Result<(HitOutcome, u64), ExtractError> {
        let Some(bvh) = &self.bvh else {
            return Ok((HitOutcome::NoMatch(NoMatchReason::NoFreeBoundary), 0));
        };
        let p = station.point();
        let t = station.t();
        let s = self.search;
        let nf = || ExtractError::NonFinite { station: index };
        let candidates = bvh.sphere(p, s).map_err(|err| ExtractError::Index { station: Some(index), err })?;
        let tested = count_of(candidates.len());
        if tested > MAX_CANDIDATES_PER_STATION {
            return Err(ExtractError::WorkBudget {
                station: index,
                candidates: tested,
                limit: MAX_CANDIDATES_PER_STATION,
            });
        }
        let mut best: Option<EdgePoint> = None;
        let mut beyond: u64 = 0;
        for &e in &candidates {
            let seg = usize::try_from(e).ok().and_then(|k| self.segments.get(k)).ok_or(ExtractError::Inconsistent)?;
            let Some((x, crossing)) = cross(t, p, seg.a, seg.b).ok_or_else(nf)? else {
                continue;
            };
            let d = distance(x, p).ok_or_else(nf)?;
            if total_cmp(d, s).map_err(|_| nf())? == Ordering::Greater {
                beyond = beyond.saturating_add(1);
                continue;
            }
            match &mut best {
                None => {
                    best =
                        Some(EdgePoint { point: x, distance: d, edge: seg.edge, crossing, tied: 0, tied_distinct: 0 })
                }
                Some(b) => match total_cmp(d, b.distance).map_err(|_| nf())? {
                    Ordering::Less => {
                        *b = EdgePoint { point: x, distance: d, edge: seg.edge, crossing, tied: 0, tied_distinct: 0 }
                    }
                    Ordering::Equal => {
                        b.tied = b.tied.saturating_add(1);
                        if x != b.point {
                            b.tied_distinct = b.tied_distinct.saturating_add(1);
                        }
                    }
                    Ordering::Greater => {}
                },
            }
        }
        let outcome = match best {
            Some(b) => HitOutcome::Valid(b),
            None => HitOutcome::NoMatch(NoMatchReason::NoCrossingWithinSearch { crossings_beyond: beyond }),
        };
        Ok((outcome, tested))
    }
}

// ---------------------------------------------------------------- geometry

pub(crate) fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(crate) fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    let x = a[0] * b[0];
    let y = a[1] * b[1];
    let z = a[2] * b[2];
    let xy = x + y;
    xy + z
}

/// `a + l (b - a)`, one operation at a time.
pub(crate) fn lerp(a: [f64; 3], b: [f64; 3], l: f64) -> [f64; 3] {
    let mut out = a;
    for ((o, &ak), &bk) in out.iter_mut().zip(a.iter()).zip(b.iter()) {
        let step = l * (bk - ak);
        *o = ak + step;
    }
    out
}

pub(crate) fn distance(x: [f64; 3], p: [f64; 3]) -> Option<f64> {
    let d = sub(x, p);
    let h = hypot(d[0], d[1]).ok()?;
    let r = hypot(h, d[2]).ok()?;
    r.is_finite().then_some(r)
}

/// The point of segment `a b` nearest `p` (`a` for a segment whose squared length rounds to 0).
fn nearest_on_segment(p: [f64; 3], a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    let ab = sub(b, a);
    let len2 = dot(ab, ab);
    if len2 <= 0.0 || !len2.is_finite() {
        return a;
    }
    let u = dot(sub(p, a), ab) / len2;
    if u <= 0.0 {
        a
    } else if u >= 1.0 {
        b
    } else {
        lerp(a, b, u)
    }
}

/// The crossing of segment `a b` with the plane through `p` normal to `t`, if any; `None`
/// (outer) on a non-finite input.
fn cross(t: [f64; 3], p: [f64; 3], a: [f64; 3], b: [f64; 3]) -> Option<Option<([f64; 3], Crossing)>> {
    let sa = plane_side(t, a, p)?;
    let sb = plane_side(t, b, p)?;
    Some(match (sa, sb) {
        (Ordering::Equal, Ordering::Equal) => Some((nearest_on_segment(p, a, b), Crossing::InPlane)),
        (Ordering::Equal, _) => Some((a, Crossing::AtVertex)),
        (_, Ordering::Equal) => Some((b, Crossing::AtVertex)),
        (Ordering::Less, Ordering::Greater) | (Ordering::Greater, Ordering::Less) => {
            let da = dot(t, sub(a, p)).abs();
            let db = dot(t, sub(b, p)).abs();
            let den = da + db;
            let x = if den > 0.0 && den.is_finite() { lerp(a, b, da / den) } else { nearest_on_segment(p, a, b) };
            Some((x, Crossing::Interior))
        }
        _ => None,
    })
}

/// The exact sign of `t · (x - p)`: on which side of the plane through `p` normal to `t` the
/// point `x` lies (`Equal`: on the plane). Evaluated without rounding as
/// `sum_k t_k x_k - sum_k t_k p_k` in a 4352-bit two's-complement integer accumulator (every
/// binary64 product is an integer multiple of `2^-2148` below `2^2048`), so the answer is
/// right for every finite input, subnormal and underflowing products included. `None` if an
/// input is not finite.
pub fn plane_side(t: [f64; 3], x: [f64; 3], p: [f64; 3]) -> Option<Ordering> {
    if !t.iter().chain(x.iter()).chain(p.iter()).all(|v| v.is_finite()) {
        return None;
    }
    let mut acc = Wide::default();
    for ((&tk, &xk), &pk) in t.iter().zip(x.iter()).zip(p.iter()) {
        acc.add_product(tk, xk, false);
        acc.add_product(tk, pk, true);
    }
    Some(acc.sign())
}

/// The exact sign of `sum_i (+/-) a_i b_i` over `terms = [(a_i, b_i, negate_i)]` (`negate_i`:
/// the product is subtracted), in the same accumulator as [`plane_side`], so it is right for
/// every finite input, subnormal and underflowing products included (the accumulator has more
/// than 150 bits of headroom above the largest product). `None` if an input is not finite.
pub(crate) fn exact_sign(terms: &[(f64, f64, bool)]) -> Option<Ordering> {
    if !terms.iter().all(|(a, b, _)| a.is_finite() && b.is_finite()) {
        return None;
    }
    let mut acc = Wide::default();
    for &(a, b, negate) in terms {
        acc.add_product(a, b, negate);
    }
    Some(acc.sign())
}

/// Limbs of the exact accumulator: products span bit offsets `0 ..= 4196` above `2^-2148`
/// (`(971 + 971 + 2148) + 106`), plus sign and carry room.
const LIMBS: usize = 68;
/// `-(smallest product exponent)`: `2 * 1074`.
const PRODUCT_BIAS: i32 = 2148;

/// A two's-complement integer of `64 * LIMBS` bits in units of `2^-2148`, least limb first.
struct Wide([u64; LIMBS]);

impl Default for Wide {
    fn default() -> Self {
        Wide([0; LIMBS])
    }
}

/// `x = (-1)^neg * m * 2^e` exactly, for finite `x`.
fn parts(x: f64) -> (bool, u64, i32) {
    let bits = x.to_bits();
    let neg = bits >> 63 == 1;
    let biased = ((bits >> 52) & 0x7ff) as i32;
    let frac = bits & ((1u64 << 52) - 1);
    if biased == 0 {
        (neg, frac, -1074)
    } else {
        (neg, frac | (1u64 << 52), biased - 1075)
    }
}

impl Wide {
    /// Adds (`negate == false`) or subtracts the exact product `a * b`.
    fn add_product(&mut self, a: f64, b: f64, negate: bool) {
        let (na, ma, ea) = parts(a);
        let (nb, mb, eb) = parts(b);
        if ma == 0 || mb == 0 {
            return;
        }
        let m = u128::from(ma) * u128::from(mb);
        let neg = (na != nb) != negate;
        // ea, eb >= -1074, so the offset is at least 0; at most 971 + 971 + 2148.
        let offset = usize::try_from(ea + eb + PRODUCT_BIAS).unwrap_or(0);
        let word = offset / 64;
        let sh = (offset % 64) as u32;
        let lo = m as u64;
        let hi = (m >> 64) as u64;
        let l0 = lo << sh;
        let l1 = if sh == 0 { hi } else { (hi << sh) | (lo >> (64 - sh)) };
        let l2 = if sh == 0 { 0 } else { hi >> (64 - sh) };
        let mut carry = false;
        for (k, limb) in self.0.iter_mut().skip(word).enumerate() {
            let d = match k {
                0 => l0,
                1 => l1,
                2 => l2,
                _ => {
                    if !carry {
                        break;
                    }
                    0
                }
            };
            if neg {
                let (r, b1) = limb.overflowing_sub(d);
                let (r, b2) = r.overflowing_sub(u64::from(carry));
                *limb = r;
                carry = b1 || b2;
            } else {
                let (r, c1) = limb.overflowing_add(d);
                let (r, c2) = r.overflowing_add(u64::from(carry));
                *limb = r;
                carry = c1 || c2;
            }
        }
    }

    fn sign(&self) -> Ordering {
        match self.0.last() {
            Some(top) if top >> 63 == 1 => Ordering::Less,
            _ if self.0.iter().all(|&l| l == 0) => Ordering::Equal,
            _ => Ordering::Greater,
        }
    }
}
