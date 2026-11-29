//! Tangency-break edge method (spec node `SCAN.EDGE.EST.TANG`, D-028 option A).
//!
//! The actual edge at a station is where the measured surface normal, walking outward across
//! the edge in the station plane, first departs from the nominal surface normal `n` by more
//! than a threshold angle `theta`. It suits one-sided sheet scans, where no edge face is
//! captured.
//!
//! Method ID [`TANGENCY_BREAK`], version [`TANGENCY_BREAK_VERSION`], determinism class D0,
//! registered in [`crate::extract::extract_edge`]. Every hit, `VALID` or `NO_MATCH`, records
//! the ID, the version and the parameters it ran with, defaults filled in, so `theta`, `w` and
//! `k` are always present in [`crate::extract::EdgeHit::params`] (REQ-005).
//!
//! # Samples (REQ-001)
//!
//! For a station `(p, t, n, b)` with search distance `s` and slab half-width `w`:
//!
//! * **Cloud**: the candidates are the samples in the box `[p - s, p + s]` (bounds rounded to
//!   nearest, which never excludes a sample within `s`), from a `GEO.INDEX.KDTREE` box query, in
//!   ascending index. The sample's normal is its measured normal.
//! * **Mesh**: the candidates are the triangles whose bounding box is within `s` of `p`, from a
//!   `GEO.INDEX.BVH` sphere query (conservative), in ascending triangle index. Each is cut by the
//!   station plane exactly as `projected_silhouette` cuts it ([`crate::est::silh`]: corner sides
//!   decided exactly, crossings `a + l (b - a)` from the rounded signed distances). The sample is
//!   the midpoint of the cut segment, `x + 0.5 (y - x)` (rounded); for a triangle lying in the
//!   plane, its centroid `((a + b) + c) / 3`. A triangle that does not meet the plane, or only
//!   touches it at a corner (that corner is an end of its neighbours' cut segments), gives no
//!   sample. The sample's normal is the triangle's face normal: the cross product
//!   `(b - a) x (c - a)` (rounded, one operation at a time), scaled by `2^600` when its largest
//!   component is below `2^-500` (exact) and divided by its length. A triangle whose cross
//!   product rounds to the zero vector has no face normal.
//! * A candidate is a **slab sample** when it lies within `s` of `p` (`|x - p|^2 <= s^2`) and
//!   in the slab `|t · (x - p)| <= w`, both decided **exactly** and both bounds included (a mesh
//!   sample lies on the plane up to the rounding of its cut, so for a mesh the slab only bounds
//!   that rounding). A slab sample without a normal is skipped and counted
//!   ([`TangencyPoint::no_normal`]); the others are the **usable** samples.
//! * The usable samples are ordered by `u = b · (x - p)` ascending, compared **exactly**
//!   (`b · (x - y)` as an exact sum of products). Samples of exactly equal `u` are ordered by
//!   their coordinates `x`, `y`, `z`, then their normal's components (numeric order, `-0 = +0`),
//!   and only samples equal in all of these by lowest index; such samples are the same point
//!   with the same normal, so the hit does not depend on the order of the input (only the
//!   reported sample index can).
//! * The angle of a sample is `atan2(|m x n|, m · n)` (`atan2` and `hypot` from `fid_num::f`,
//!   the cross product one operation at a time), well conditioned at every angle and independent
//!   of the normal's length (`GEO.TYPES` keeps a cloud normal within `1e-9` of unit length and
//!   never normalises it).
//!
//! # The break (REQ-002, REQ-003)
//!
//! A sample **exceeds** the threshold when its angle is greater than `theta` (rounded angles,
//! compared in total order; equal does not exceed). The run start `i` is the first sample in
//! the order that starts a run of `k` consecutive exceeding samples. The edge point is placed
//! between sample `i - 1` (which does not exceed, since `i` is the first start) and sample `i`:
//! `lambda = (theta - a(i-1)) / (a(i) - a(i-1))` in `[0, 1]`, the point `x(i-1) + lambda
//! (x(i) - x(i-1))` (rounded, one operation at a time), projected onto the station plane,
//! `x - (t · (x - p)) t`. Both samples lie within `s` and the ball is convex, so the exact
//! construction lies within `s`; the reported point is its rounded evaluation.
//!
//! `NO_MATCH` ([`NoMatchReason`]):
//!
//! * fewer than `k + 1` usable samples ([`NoMatchReason::TooFewSamples`], REQ-003);
//! * no run of `k` exceeding samples ([`NoMatchReason::NoTangencyBreak`], REQ-003);
//! * the run starts at the first usable sample ([`NoMatchReason::BreakAtFirstSample`]): there is
//!   no sample `i - 1` to interpolate from, so the break lies before the data and REQ-002 cannot
//!   place it.
//!
//! Each carries the usable and skipped counts. A `VALID` hit reports both samples, their
//! angles, `lambda`, and how many other usable samples have exactly the same `u` as each of the
//! two (the tie order above decided between them: [`TangencyPoint::tied_before`],
//! [`TangencyPoint::tied_start`]). Tied samples count as consecutive samples, so in a dense slab
//! one profile column of `k` tied samples can make a run by itself.
//!
//! # Parameters and refusals (fail closed)
//!
//! Besides the search distance the method takes [`THETA_RAD`] (`theta`, radians, in
//! `(0, pi)`, default [`DEFAULT_THETA_RAD`] = 30 degrees [unverified]), [`SLAB_HALF_WIDTH_M`]
//! (`w`, metres, in `(0, 2^500]`) and [`PERSISTENCE`] (`k`, an integer in
//! `1..=`[`MAX_PERSISTENCE`], default [`DEFAULT_PERSISTENCE`]). In order:
//!
//! * any other named parameter (`scan.edge.unsupported_param`);
//! * `w` missing (`scan.edge.bad_parameter`, [`MethodParamFault::Missing`]): its default "half
//!   the station spacing" needs the spacing, which a slice of stations does not carry; the caller
//!   that placed the stations passes [`default_slab_half_width`] of them;
//! * `w`, `theta` or `k` out of range, `k` not an integer (`scan.edge.bad_parameter`,
//!   [`MethodParamFault::OutOfRange`]);
//! * for a cloud, in this order: no samples (`scan.edge.empty_actual`); no normal channel
//!   (`scan.edge.normals_required`, REQ-004); coordinates the index refuses, for example beyond
//!   `2^500` m (`scan.edge.index`);
//! * for a mesh, in this order: no triangle of three distinct vertices
//!   (`scan.edge.empty_actual`); an edge shared by three or more triangles
//!   (`scan.edge.nonmanifold_actual`); adjacent triangles of opposite orientation
//!   (`scan.edge.misoriented_actual`: a flipped face normal would read as a 180-degree break);
//!   coordinates the index refuses (`scan.edge.index`); no triangle with a face normal
//!   (`scan.edge.normals_required`).
//!
//! A `GEO.TYPES` cloud either has no normal channel or a normal for every sample, each finite
//! and of unit length within `1e-9` (REQ-GEO.TYPES.POINTS-004), so the skip of REQ-004 never
//! fires for a cloud; for a mesh it skips the triangles without a face normal.
//!
//! # Bounds
//!
//! Preparation copies the cloud's coordinates and normals (or the triangles' corners and face
//! normals) and builds one index, `O(N log N)` time and `O(N)` memory, every working
//! allocation fallible. Each station then tests at most
//! [`MAX_TANGENCY_CANDIDATES_PER_STATION`] candidates, a provisional engineering bound
//! [unverified]: a station with more is refused (`scan.edge.work_budget`) before any is tested,
//! so per station the work is `O(C log C)` for `C` candidates (one sort; a cut is constant
//! work per triangle) and the memory `O(C)`,
//! and whether a station is refused never depends on how the caller splits the stations into
//! calls. No recursion, no unbounded loop.
//!
//! # Determinism (REQ-005, D0, KNP-1)
//!
//! IEEE 754 binary64 `+ - * /` one operation at a time (no FMA), `atan2` and `hypot` from
//! `fid_num::f`, exact integer sums for every inclusion and order decision, comparisons in
//! total order, no hash containers, no threads: the hits are a pure function of the inputs,
//! bit-identical on every platform and however the caller splits the stations across threads.

use core::cmp::Ordering;
use core::f64::consts::{FRAC_PI_6, PI};

use fid_geo_index::{PointTree, PrimitiveBvh, COORD_LIMIT};
use fid_geo_types::{Aabb, Mesh, PointBuffer, PointCloud};
use fid_num::f::{atan2, total_cmp};
use fid_types::Determinism;

use crate::est::silh::{copy_column, cut_triangle, in_slab, inside, Cut, SLAB_HALF_WIDTH_M};
use crate::extract::{
    bytes_of, count_of, distance, dot, lerp, plane_side, sub, ActualView, EdgeMethod, ExtractError, HitOutcome,
    MethodParamFault, MethodParams, NoMatchReason,
};
use crate::nominal::{NominalStations, Station};

/// The method ID of the tangency-break method.
pub const TANGENCY_BREAK: &str = "tangency_break";

/// The method version recorded with every hit (REQ-005).
pub const TANGENCY_BREAK_VERSION: &str = "1.0.0";

/// The name of the threshold angle parameter `theta`, radians.
pub const THETA_RAD: &str = "theta_rad";

/// The name of the persistence parameter `k` (an integer number of samples).
pub const PERSISTENCE: &str = "persistence";

/// The default threshold angle: 30 degrees, a placeholder until D-028's confirmation with
/// sheet-metal users [unverified].
pub const DEFAULT_THETA_RAD: f64 = FRAC_PI_6;

/// The default persistence `k`.
pub const DEFAULT_PERSISTENCE: u32 = 3;

/// The largest accepted persistence `k`: the per-station candidate bound, since a run longer
/// than the candidates can never be found.
pub const MAX_PERSISTENCE: u32 = 1 << 16;

/// Most candidates (triangles or samples) one station may test; a station with more is refused
/// (`scan.edge.work_budget`). A provisional engineering bound [unverified], the same as the
/// projected-silhouette method's: per station, so the refusal does not depend on how the
/// stations are split.
pub const MAX_TANGENCY_CANDIDATES_PER_STATION: u64 = 1 << 16;

/// `2^600` and `2^-500`: the exact rescaling of a tiny cross product before it is normalised.
const SCALE_UP: f64 = f64::from_bits((1023 + 600) << 52);
const TINY: f64 = f64::from_bits((1023 - 500) << 52);

/// The default slab half-width for stations placed by `SCAN.EDGE.NOMEDGE`: half their spacing
/// (REQ-001). Pass it as [`SLAB_HALF_WIDTH_M`].
pub fn default_slab_half_width(stations: &NominalStations) -> f64 {
    0.5 * stations.spacing()
}

/// Where a tangency sample came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TangencySource {
    /// Cloud sample `sample`, with its measured normal.
    Sample { sample: u64 },
    /// The midpoint of mesh triangle `triangle`'s cut with the station plane (its centroid if it
    /// lies in the plane), with its face normal.
    Triangle { triangle: u64 },
}

/// One of the two samples the edge point is interpolated between.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TangencySample {
    source: TangencySource,
    point: [f64; 3],
    angle: f64,
}

impl TangencySample {
    /// The sample or triangle.
    pub fn source(&self) -> TangencySource {
        self.source
    }
    /// The sample point (a cloud sample, or the midpoint of a triangle's cut), in the actual
    /// data's frame.
    pub fn point(&self) -> [f64; 3] {
        self.point
    }
    /// The angle of its normal to the station's `n`, radians (rounded).
    pub fn angle(&self) -> f64 {
        self.angle
    }
}

/// An actual edge point of the tangency break.
#[derive(Debug, Clone, PartialEq)]
pub struct TangencyPoint {
    point: [f64; 3],
    u: f64,
    v: f64,
    distance: f64,
    lambda: f64,
    before: TangencySample,
    start: TangencySample,
    usable: u64,
    no_normal: u64,
    tied_before: u64,
    tied_start: u64,
}

impl TangencyPoint {
    /// The point, on the station plane, in the actual data's frame.
    pub fn point(&self) -> [f64; 3] {
        self.point
    }
    /// `u = b · (x - p)` at the point, metres: the trim component (rounded evaluation).
    pub fn u(&self) -> f64 {
        self.u
    }
    /// `v = n · (x - p)` at the point, metres: the normal component (rounded evaluation).
    pub fn v(&self) -> f64 {
        self.v
    }
    /// The distance of the point from the station point (`hypot`, rounded).
    pub fn distance(&self) -> f64 {
        self.distance
    }
    /// The interpolation fraction in `[0, 1]` from [`TangencyPoint::before`] to
    /// [`TangencyPoint::start`].
    pub fn lambda(&self) -> f64 {
        self.lambda
    }
    /// Sample `i - 1`: the last usable sample before the run (its angle does not exceed theta).
    pub fn before(&self) -> TangencySample {
        self.before
    }
    /// Sample `i`: the first sample of the run of `k` exceeding samples.
    pub fn start(&self) -> TangencySample {
        self.start
    }
    /// Usable slab samples (within the search distance and the slab, with a normal).
    pub fn usable(&self) -> u64 {
        self.usable
    }
    /// Slab samples skipped because they have no normal (mesh triangles without a face normal).
    pub fn no_normal(&self) -> u64 {
        self.no_normal
    }
    /// Other usable samples with exactly the same `u` as sample `i - 1`.
    pub fn tied_before(&self) -> u64 {
        self.tied_before
    }
    /// Other usable samples with exactly the same `u` as sample `i`.
    pub fn tied_start(&self) -> u64 {
        self.tied_start
    }
}

enum Data {
    Cloud { points: PointBuffer, normals: Vec<[f64; 3]>, tree: PointTree },
    Mesh { corners: Vec<[[f64; 3]; 3]>, normals: Vec<Option<[f64; 3]>>, bvh: PrimitiveBvh },
}

/// The tangency-break method (`tangency_break`, D0): see the module documentation.
pub struct TangencyBreak {
    search: f64,
    w: f64,
    theta: f64,
    k: u32,
    data: Data,
}

impl EdgeMethod for TangencyBreak {
    const ID: &'static str = TANGENCY_BREAK;
    const DETERMINISM: Determinism = Determinism::D0;
    const VERSION: Option<&'static str> = Some(TANGENCY_BREAK_VERSION);
    const MAX_CANDIDATES: u64 = MAX_TANGENCY_CANDIDATES_PER_STATION;

    fn prepare(actual: &ActualView<'_>, params: &MethodParams) -> Result<Self, ExtractError> {
        let known = |n: &str| n == SLAB_HALF_WIDTH_M || n == THETA_RAD || n == PERSISTENCE;
        if let Some((name, _)) = params.named().iter().find(|(n, _)| !known(n)) {
            return Err(ExtractError::UnsupportedParam { method: Self::ID, name: name.clone() });
        }
        let refuse = |name, fault| ExtractError::MethodParam { method: Self::ID, name, fault };
        let w = params.get(SLAB_HALF_WIDTH_M).ok_or_else(|| refuse(SLAB_HALF_WIDTH_M, MethodParamFault::Missing))?;
        let w_ok = w > 0.0 && w <= COORD_LIMIT;
        if !w_ok {
            return Err(refuse(SLAB_HALF_WIDTH_M, MethodParamFault::OutOfRange));
        }
        let theta = params.get(THETA_RAD).unwrap_or(DEFAULT_THETA_RAD);
        let theta_ok = theta > 0.0 && theta < PI;
        if !theta_ok {
            return Err(refuse(THETA_RAD, MethodParamFault::OutOfRange));
        }
        let k = match params.get(PERSISTENCE) {
            None => DEFAULT_PERSISTENCE,
            Some(v) => persistence(v).ok_or_else(|| refuse(PERSISTENCE, MethodParamFault::OutOfRange))?,
        };
        let data = match actual {
            ActualView::Cloud(cloud) => prepare_cloud(cloud)?,
            ActualView::Mesh(mesh) => prepare_mesh(mesh)?,
        };
        Ok(TangencyBreak { search: params.search(), w, theta, k, data })
    }

    fn recorded_params(&self, given: &MethodParams) -> Result<MethodParams, ExtractError> {
        let mut out = given.clone();
        if out.get(THETA_RAD).is_none() {
            out = out.with_param(THETA_RAD, self.theta)?;
        }
        if out.get(PERSISTENCE).is_none() {
            out = out.with_param(PERSISTENCE, f64::from(self.k))?;
        }
        Ok(out)
    }

    fn hit(&self, station: &Station, index: usize) -> Result<(HitOutcome, u64), ExtractError> {
        let (samples, no_normal, tested) = match &self.data {
            Data::Cloud { points, normals, tree } => cloud_samples(points, normals, tree, self, station, index)?,
            Data::Mesh { corners, normals, bvh } => mesh_samples(corners, normals, bvh, self, station, index)?,
        };
        let outcome = decide(samples, no_normal, self, station, index)?;
        Ok((outcome, tested))
    }
}

/// `k` from its parameter value: an integer in `1..=MAX_PERSISTENCE`.
fn persistence(v: f64) -> Option<u32> {
    let in_range = (1.0..=f64::from(MAX_PERSISTENCE)).contains(&v);
    if !in_range || v.fract() != 0.0 {
        return None;
    }
    // An integer in [1, 2^16]: the conversion is exact.
    Some(v as u32)
}

// ---------------------------------------------------------------- preparation

fn prepare_cloud(cloud: &PointCloud) -> Result<Data, ExtractError> {
    if cloud.is_empty() {
        return Err(ExtractError::EmptyActual);
    }
    let Some([nx, ny, nz]) = &cloud.attributes().normal else {
        return Err(ExtractError::NormalsRequired { method: TANGENCY_BREAK });
    };
    let buf = cloud.buffer();
    let points = PointBuffer::new(copy_column(&buf.x)?, copy_column(&buf.y)?, copy_column(&buf.z)?);
    let tree = PointTree::build(&points, 1).map_err(|err| ExtractError::PointIndex { station: None, err })?;
    let mut normals: Vec<[f64; 3]> = Vec::new();
    normals
        .try_reserve_exact(nx.len())
        .map_err(|_| ExtractError::AllocationFailed { bytes: bytes_of::<[f64; 3]>(nx.len()) })?;
    for ((&a, &b), &c) in nx.iter().zip(ny).zip(nz) {
        normals.push([a, b, c]);
    }
    Ok(Data::Cloud { points, normals, tree })
}

fn prepare_mesh(mesh: &Mesh) -> Result<Data, ExtractError> {
    let facts = mesh.facts();
    let n = mesh.triangle_count();
    if facts.degenerate >= n {
        return Err(ExtractError::EmptyActual);
    }
    if facts.nonmanifold_edges > 0 {
        return Err(ExtractError::NonmanifoldActual { edges: facts.nonmanifold_edges });
    }
    if facts.misoriented_pairs > 0 {
        return Err(ExtractError::MisorientedActual { pairs: facts.misoriented_pairs });
    }
    let len = usize::try_from(n).map_err(|_| ExtractError::AllocationFailed { bytes: u64::MAX })?;
    let mut corners: Vec<[[f64; 3]; 3]> = Vec::new();
    corners
        .try_reserve_exact(len)
        .map_err(|_| ExtractError::AllocationFailed { bytes: bytes_of::<[[f64; 3]; 3]>(len) })?;
    let mut payload: Vec<u64> = Vec::new();
    payload.try_reserve_exact(len).map_err(|_| ExtractError::AllocationFailed { bytes: bytes_of::<u64>(len) })?;
    for (ti, tri) in mesh.triangles().enumerate() {
        let mut c = [[0.0; 3]; 3];
        for (slot, &v) in c.iter_mut().zip(tri.iter()) {
            *slot = mesh.vertex(v).ok_or(ExtractError::Inconsistent)?;
        }
        corners.push(c);
        payload.push(count_of(ti));
    }
    // The index refuses coordinates beyond 2^500 first, so the cross products below are finite.
    let bvh = PrimitiveBvh::build_triangles(mesh.frame(), &corners, &payload, 1)
        .map_err(|err| ExtractError::Index { station: None, err })?;
    let mut normals: Vec<Option<[f64; 3]>> = Vec::new();
    normals
        .try_reserve_exact(len)
        .map_err(|_| ExtractError::AllocationFailed { bytes: bytes_of::<Option<[f64; 3]>>(len) })?;
    for tri in &corners {
        normals.push(face_normal(tri)?);
    }
    if normals.iter().all(Option::is_none) {
        return Err(ExtractError::NormalsRequired { method: TANGENCY_BREAK });
    }
    Ok(Data::Mesh { corners, normals, bvh })
}

/// `((a + b) + c) / 3` per coordinate; `None` if not finite.
fn centroid(tri: &[[f64; 3]; 3]) -> Option<[f64; 3]> {
    let [a, b, c] = *tri;
    let mut out = [0.0; 3];
    for (k, o) in out.iter_mut().enumerate() {
        let ab = a.get(k)? + b.get(k)?;
        let abc = ab + c.get(k)?;
        *o = abc / 3.0;
    }
    out.iter().all(|x| x.is_finite()).then_some(out)
}

/// The unit face normal `(b - a) x (c - a) / |..|` (module documentation); `None` when the
/// cross product rounds to the zero vector. `Inconsistent` if it is not finite (unreachable
/// for coordinates the index accepted).
fn face_normal(tri: &[[f64; 3]; 3]) -> Result<Option<[f64; 3]>, ExtractError> {
    let [a, b, c] = *tri;
    let mut cr = cross(sub(b, a), sub(c, a));
    if !cr.iter().all(|x| x.is_finite()) {
        return Err(ExtractError::Inconsistent);
    }
    if cr.iter().all(|&x| x == 0.0) {
        return Ok(None);
    }
    if cr.iter().all(|x| x.abs() < TINY) {
        for x in cr.iter_mut() {
            *x *= SCALE_UP;
        }
    }
    let len = distance(cr, [0.0; 3]).ok_or(ExtractError::Inconsistent)?;
    if len <= 0.0 {
        return Err(ExtractError::Inconsistent);
    }
    let [x, y, z] = cr;
    Ok(Some([x / len, y / len, z / len]))
}

/// `a x b`, each component `p q - r s` one operation at a time.
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    let [a0, a1, a2] = a;
    let [b0, b1, b2] = b;
    let diff = |p: f64, q: f64, r: f64, s: f64| {
        let left = p * q;
        let right = r * s;
        left - right
    };
    [diff(a1, b2, a2, b1), diff(a2, b0, a0, b2), diff(a0, b1, a1, b0)]
}

// ---------------------------------------------------------------- per station

/// A usable slab sample.
struct Sample {
    x: [f64; 3],
    m: [f64; 3],
    source: TangencySource,
    index: u64,
}

/// The usable samples of one station, the slab samples skipped for want of a normal, and the
/// candidates tested.
type Gathered = (Vec<Sample>, u64, u64);

fn budget(index: usize, tested: u64) -> Result<(), ExtractError> {
    if tested > MAX_TANGENCY_CANDIDATES_PER_STATION {
        return Err(ExtractError::WorkBudget {
            station: index,
            candidates: tested,
            limit: MAX_TANGENCY_CANDIDATES_PER_STATION,
        });
    }
    Ok(())
}

fn reserve(len: usize) -> Result<Vec<Sample>, ExtractError> {
    let mut out = Vec::new();
    out.try_reserve_exact(len).map_err(|_| ExtractError::AllocationFailed { bytes: bytes_of::<Sample>(len) })?;
    Ok(out)
}

/// Whether `x` is a slab sample of the station: within `s` of `p` and in the slab.
fn in_station(x: [f64; 3], m: &TangencyBreak, station: &Station, index: usize) -> Result<bool, ExtractError> {
    let nf = || ExtractError::NonFinite { station: index };
    let p = station.point();
    Ok(inside(x, p, m.search).ok_or_else(nf)? && in_slab(station.t(), x, p, m.w).ok_or_else(nf)?)
}

fn cloud_samples(
    points: &PointBuffer,
    normals: &[[f64; 3]],
    tree: &PointTree,
    m: &TangencyBreak,
    station: &Station,
    index: usize,
) -> Result<Gathered, ExtractError> {
    let nf = || ExtractError::NonFinite { station: index };
    let [p0, p1, p2] = station.point();
    let s = m.search;
    // Rounded to nearest, so every coordinate within s of p's lies inside (module docs).
    let query = Aabb::new([p0 - s, p1 - s, p2 - s], [p0 + s, p1 + s, p2 + s]).map_err(|_| nf())?;
    let candidates =
        tree.in_box(points, &query).map_err(|err| ExtractError::PointIndex { station: Some(index), err })?;
    let tested = count_of(candidates.len());
    budget(index, tested)?;
    let mut out = reserve(candidates.len())?;
    for &i in &candidates {
        let x = points.point(i).ok_or(ExtractError::Inconsistent)?;
        if !in_station(x, m, station, index)? {
            continue;
        }
        let normal = usize::try_from(i).ok().and_then(|k| normals.get(k)).ok_or(ExtractError::Inconsistent)?;
        out.push(Sample { x, m: *normal, source: TangencySource::Sample { sample: i }, index: i });
    }
    Ok((out, 0, tested))
}

fn mesh_samples(
    corners: &[[[f64; 3]; 3]],
    normals: &[Option<[f64; 3]>],
    bvh: &PrimitiveBvh,
    m: &TangencyBreak,
    station: &Station,
    index: usize,
) -> Result<Gathered, ExtractError> {
    let candidates =
        bvh.sphere(station.point(), m.search).map_err(|err| ExtractError::Index { station: Some(index), err })?;
    let tested = count_of(candidates.len());
    budget(index, tested)?;
    let mut out = reserve(candidates.len())?;
    let mut no_normal: u64 = 0;
    let (p, t) = (station.point(), station.t());
    for &ti in &candidates {
        let k = usize::try_from(ti).map_err(|_| ExtractError::Inconsistent)?;
        let tri = corners.get(k).ok_or(ExtractError::Inconsistent)?;
        let x = match cut_triangle(t, p, tri, index)? {
            Cut::Empty | Cut::Point(_) => continue,
            Cut::Segment((a, _), (b, _)) => lerp(a, b, 0.5),
            Cut::Coplanar(_) => centroid(tri).ok_or(ExtractError::NonFinite { station: index })?,
        };
        if !in_station(x, m, station, index)? {
            continue;
        }
        match normals.get(k).ok_or(ExtractError::Inconsistent)? {
            Some(normal) => {
                out.push(Sample { x, m: *normal, source: TangencySource::Triangle { triangle: ti }, index: ti })
            }
            None => no_normal = no_normal.saturating_add(1),
        }
    }
    Ok((out, no_normal, tested))
}

/// The angle of `m` to `n`, radians (module documentation); `None` on a non-finite input.
fn angle(m: [f64; 3], n: [f64; 3]) -> Option<f64> {
    let sine = distance(cross(m, n), [0.0; 3])?;
    let cosine = dot(m, n);
    if !cosine.is_finite() {
        return None;
    }
    atan2(sine, cosine).ok()
}

/// The canonical order of the usable samples (module documentation): exact `u`, then the
/// coordinates, then the normal (numeric order, `-0 = +0`; every value is finite here), then
/// the index.
fn canonical(b: [f64; 3], x: &Sample, y: &Sample) -> Ordering {
    let by_u = plane_side(b, x.x, y.x).unwrap_or(Ordering::Equal);
    let mut by_position = Ordering::Equal;
    for (a, c) in x.x.iter().chain(x.m.iter()).zip(y.x.iter().chain(y.m.iter())) {
        by_position = a.partial_cmp(c).unwrap_or(Ordering::Equal);
        if by_position != Ordering::Equal {
            break;
        }
    }
    by_u.then(by_position).then_with(|| x.index.cmp(&y.index))
}

/// Other samples in `sorted` with exactly the same `u` as sample `i` (they are adjacent).
fn ties(sorted: &[Sample], i: usize, b: [f64; 3]) -> Option<u64> {
    let x = sorted.get(i)?.x;
    let same = |s: &Sample| plane_side(b, s.x, x).map(|o| o == Ordering::Equal);
    let mut count: u64 = 0;
    for s in sorted.get(..i)?.iter().rev() {
        if !same(s)? {
            break;
        }
        count = count.saturating_add(1);
    }
    for s in sorted.get(i + 1..)? {
        if !same(s)? {
            break;
        }
        count = count.saturating_add(1);
    }
    Some(count)
}

fn decide(
    mut samples: Vec<Sample>,
    no_normal: u64,
    m: &TangencyBreak,
    station: &Station,
    index: usize,
) -> Result<HitOutcome, ExtractError> {
    let nf = || ExtractError::NonFinite { station: index };
    let usable = count_of(samples.len());
    let needed = u64::from(m.k).saturating_add(1);
    if usable < needed {
        return Ok(HitOutcome::NoMatch(NoMatchReason::TooFewSamples { usable, needed, no_normal }));
    }
    let (p, t, n, b) = (station.point(), station.t(), station.n(), station.b());
    // Every coordinate is finite here (validated by GEO.TYPES and the inclusion tests above),
    // so the exact comparison always has an answer; the fallback is never taken.
    let finite =
        b.iter().all(|c| c.is_finite()) && samples.iter().all(|s| s.x.iter().chain(s.m.iter()).all(|c| c.is_finite()));
    if !finite {
        return Err(nf());
    }
    samples.sort_unstable_by(|x, y| canonical(b, x, y));
    let mut angles: Vec<f64> = Vec::new();
    angles
        .try_reserve_exact(samples.len())
        .map_err(|_| ExtractError::AllocationFailed { bytes: bytes_of::<f64>(samples.len()) })?;
    for s in &samples {
        angles.push(angle(s.m, n).ok_or_else(nf)?);
    }
    // The first index starting k consecutive samples above theta.
    let mut run: u32 = 0;
    let mut run_start: usize = 0;
    let mut found: Option<usize> = None;
    for (j, &a) in angles.iter().enumerate() {
        if total_cmp(a, m.theta).map_err(|_| nf())? == Ordering::Greater {
            if run == 0 {
                run_start = j;
            }
            run = run.saturating_add(1);
            if run >= m.k {
                found = Some(run_start);
                break;
            }
        } else {
            run = 0;
        }
    }
    let Some(i) = found else {
        return Ok(HitOutcome::NoMatch(NoMatchReason::NoTangencyBreak { usable, no_normal }));
    };
    let Some(before) = i.checked_sub(1) else {
        return Ok(HitOutcome::NoMatch(NoMatchReason::BreakAtFirstSample { usable, no_normal }));
    };
    let gone = || ExtractError::Inconsistent;
    let (s0, s1) = (samples.get(before).ok_or_else(gone)?, samples.get(i).ok_or_else(gone)?);
    let (a0, a1) = (*angles.get(before).ok_or_else(gone)?, *angles.get(i).ok_or_else(gone)?);
    // a0 <= theta < a1, so the quotient is in [0, 1] (rounding is monotone).
    let lambda = (m.theta - a0) / (a1 - a0);
    let x = lerp(s0.x, s1.x, lambda);
    let offset = dot(t, sub(x, p));
    let mut y = x;
    for (o, &tk) in y.iter_mut().zip(t.iter()) {
        let step = offset * tk;
        *o -= step;
    }
    let d = sub(y, p);
    let (u, v) = (dot(b, d), dot(n, d));
    let dist = distance(y, p).ok_or_else(nf)?;
    let ok = lambda.is_finite() && u.is_finite() && v.is_finite() && y.iter().all(|c| c.is_finite());
    if !ok {
        return Err(nf());
    }
    let tied_before = ties(&samples, before, b).ok_or_else(nf)?;
    let tied_start = ties(&samples, i, b).ok_or_else(nf)?;
    Ok(HitOutcome::Tangency(TangencyPoint {
        point: y,
        u,
        v,
        distance: dist,
        lambda,
        before: TangencySample { source: s0.source, point: s0.x, angle: a0 },
        start: TangencySample { source: s1.source, point: s1.x, angle: a1 },
        usable,
        no_normal,
        tied_before,
        tied_start,
    }))
}
