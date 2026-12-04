//! Projected-silhouette edge method (spec node `SCAN.EDGE.EST.SILH`, D-028 option C).
//!
//! The actual edge at a station is the outermost measured point in the station plane: the
//! point with the largest `u = b · (x - p)` among the data within the search distance `s` of
//! the station point `p`, in the plane through `p` normal to the nominal tangent `t` (spanned
//! by `n` and `b`). This is what a gauge or caliper laid across the edge sees: it needs no
//! threshold and includes burrs by design, and it needs wrap-around data to be meaningful
//! (on one-sided data it returns the outermost scanned point, not the edge face).
//!
//! Method ID [`PROJECTED_SILHOUETTE`], version [`PROJECTED_SILHOUETTE_VERSION`], determinism
//! class D0, registered in [`crate::extract::extract_edge`]; every hit records the ID and the
//! version ([`crate::extract::EdgeHit::method_id`], [`crate::extract::EdgeHit::method_version`])
//! and the parameters it ran with, the slab half-width `w` among them for a cloud
//! ([`SilhouettePoint::slab_half_width`]; a mesh is cut exactly and takes no `w`).
//!
//! # Mesh actual (REQ-001)
//!
//! * **Candidates**: the triangles whose bounding box is within `s` of `p`, from a
//!   `GEO.INDEX.BVH` sphere query (conservative, so no triangle within `s` is missed), in
//!   ascending triangle index. Every triangle takes part, a zero-area one too.
//! * **Cut** of a triangle with the station plane: the side of each corner, the sign of
//!   `t · (x - p)`, is decided **exactly** ([`crate::extract::plane_side`]). All three corners
//!   on the plane: the cut is the triangle's three edges. Otherwise the cut points are, in this
//!   fixed order, corner 0 if on the plane, the crossing of edge 0-1 if its corners lie strictly
//!   on opposite sides, corner 1, edge 1-2, corner 2, edge 2-0: at most two points, a segment
//!   or a single point. A crossing is `a + l (b - a)` with `l = |da| / (|da| + |db|)` from the
//!   rounded signed distances, one operation at a time; if both distances round to zero (corners
//!   within underflow of the plane) the edge midpoint is used.
//! * **Search**: only the part of the cut within `s` of `p` counts, decided **exactly**
//!   (`|x - p|^2 <= s^2` as an exact sum of products). A cut segment with both ends inside is
//!   kept whole; a segment leaving the search sphere is clipped there, the clip point found by
//!   at most [`CLIP_STEPS`] bisection steps on the segment parameter, each step keeping the
//!   last point verified inside (so a clip point is always within `s` by the exact test, at most
//!   one bisection step short of the sphere); a segment with both ends outside is clipped on both
//!   sides when its point nearest `p` (rounded) is inside, else it has no point within `s` (a
//!   segment that only grazes the sphere within that rounding counts as beyond). The candidate
//!   points of a triangle are the ends of its clipped pieces, a clip point taking the place of
//!   the end it replaces ([`CutKind::SearchBoundary`]).
//! * **Choice**: the candidate point with the largest `u`, compared **exactly**
//!   (`b · (x - y)` as an exact sum of products, on the points as computed); ties of exactly equal
//!   `u` go to the lowest triangle index, then to the first point in the triangle's order above.
//!   The number of tied points and how many of them are a different point are reported
//!   ([`SilhouettePoint::tied`], [`SilhouettePoint::tied_distinct`]): a vertex shared by several
//!   triangles ties with itself. When the chosen point is a clip point the cut continues beyond
//!   the search sphere with larger `u`, so the silhouette may lie beyond `s`; the hit says so
//!   ([`SilhouettePoint::search_limited`]).
//! * **`NO_MATCH`** (REQ-003): no candidate triangle has a cut point within `s`
//!   ([`NoMatchReason::NoCutWithinSearch`], with the number of candidates whose cut lies wholly
//!   beyond `s`).
//!
//! # Cloud actual (REQ-002)
//!
//! * **Candidates**: the samples in the box `[p - s, p + s]` (bounds rounded to nearest, which
//!   never excludes a sample within `s`), from a `GEO.INDEX.KDTREE` box query, ascending index.
//! * **Qualifying**: within `s` of `p` (exact test as above) and inside the slab
//!   `|t · (x - p)| <= w`, both bounds included, decided **exactly**.
//! * **Choice**: the qualifying sample with the largest `u` (exact comparison), ties to the
//!   lowest index, reported as for meshes; the hit point is the sample projected onto the station
//!   plane, `x - (t · (x - p)) t` (rounded), and [`SilhouettePoint::plane_offset`] is the
//!   `t · (x - p)` it was moved by.
//! * **`NO_MATCH`**: no sample qualifies ([`NoMatchReason::NoSampleInSlab`], with the number of
//!   samples within `s` but outside the slab).
//!
//! # Parameters and refusals (fail closed)
//!
//! Besides the search distance the method takes one named parameter, [`SLAB_HALF_WIDTH_M`]
//! (`w`, metres), for clouds only. In order: any other named parameter, or `w` on a mesh, is
//! refused (`scan.edge.unsupported_param`); a cloud without `w` (`scan.edge.bad_parameter`,
//! [`MethodParamFault::Missing`]: the spec's default "spacing / 2" needs a sample spacing that
//! `GEO.TYPES` clouds do not carry, so no default is guessed), or with `w` not in `(0, 2^500]`
//! (`scan.edge.bad_parameter`, [`MethodParamFault::OutOfRange`]); a cloud without samples or a
//! mesh without a triangle of three distinct vertices (`scan.edge.empty_actual`); a mesh with
//! an edge shared by three or more triangles (`scan.edge.nonmanifold_actual`); data the index
//! refuses, for example coordinates beyond `2^500` m (`scan.edge.index`).
//!
//! # Bounds
//!
//! Preparation copies the triangles' corners (or the cloud's coordinates) and builds one index,
//! `O(N log N)` time and `O(N)` memory, every working allocation fallible. Each station then
//! tests at most [`MAX_SILHOUETTE_CANDIDATES_PER_STATION`] candidates, a provisional engineering
//! bound [unverified]: a station with more is refused (`scan.edge.work_budget`) before any is
//! tested, so the work is linear in the number of stations and whether a station is refused never
//! depends on how the caller splits the stations into calls. Per candidate the work is constant
//! (at most six clips of [`CLIP_STEPS`] steps each: two per cut segment, three segments for a
//! triangle lying in the plane). No recursion, no unbounded loop.
//!
//! # Determinism (REQ-004, D0, KNP-1)
//!
//! IEEE 754 binary64 `+ - * /` one operation at a time (no FMA), `hypot` from `fid_num::f` for
//! the reported distance, exact integer sums for every sign decision, comparisons in total
//! order, no hash containers, no threads: the hits are a pure function of the inputs,
//! bit-identical on every platform and however the caller splits the stations across threads.

use core::cmp::Ordering;

use fid_geo_index::{PointTree, PrimitiveBvh, COORD_LIMIT};
use fid_geo_types::{Aabb, Mesh, PointBuffer, PointCloud};
use fid_types::Determinism;

use crate::extract::{
    bytes_of, count_of, distance, dot, exact_sign, lerp, plane_side, sub, ActualView, EdgeMethod, ExtractError,
    HitOutcome, MethodParamFault, MethodParams, NoMatchReason,
};
use crate::nominal::Station;

/// The method ID of the projected-silhouette method.
pub const PROJECTED_SILHOUETTE: &str = "projected_silhouette";

/// The method version recorded with every hit (REQ-004).
pub const PROJECTED_SILHOUETTE_VERSION: &str = "1.0.0";

/// The name of the slab half-width parameter `w`, metres (clouds only).
pub const SLAB_HALF_WIDTH_M: &str = "slab_half_width_m";

/// Most candidates (triangles or samples) one station may test; a station with more is refused
/// (`scan.edge.work_budget`). A provisional engineering bound [unverified]: a 3 mm search over a
/// 0.1 mm mesh of a wrapped sheet edge holds about 11 000 triangles, a 50 micrometre cloud about
/// 23 000 samples; per station, so the refusal does not depend on how the stations are split.
pub const MAX_SILHOUETTE_CANDIDATES_PER_STATION: u64 = 1 << 16;

/// Most bisection steps for one clip point on the search sphere.
pub const CLIP_STEPS: u32 = 80;

/// What kind of cut point a mesh silhouette point is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutKind {
    /// Corner `corner` (0, 1 or 2) of the triangle lies on the station plane.
    Vertex { corner: u8 },
    /// The edge from corner `edge` to the next corner crosses the plane in its interior.
    Crossing { edge: u8 },
    /// Where the cut leaves the search sphere: the cut continues beyond `s`.
    SearchBoundary,
}

impl CutKind {
    /// `"vertex"`, `"crossing"` or `"search_boundary"`.
    pub fn as_str(self) -> &'static str {
        match self {
            CutKind::Vertex { .. } => "vertex",
            CutKind::Crossing { .. } => "crossing",
            CutKind::SearchBoundary => "search_boundary",
        }
    }
}

/// Where a silhouette point came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SilhouetteSource {
    /// A point of the cut of mesh triangle `triangle` with the station plane.
    Triangle { triangle: u64, kind: CutKind },
    /// Cloud sample `sample`, projected onto the station plane.
    Sample { sample: u64 },
}

/// An actual edge point of the projected silhouette.
#[derive(Debug, Clone, PartialEq)]
pub struct SilhouettePoint {
    point: [f64; 3],
    u: f64,
    distance: f64,
    plane_offset: f64,
    source: SilhouetteSource,
    slab_half_width: Option<f64>,
    qualifying: u64,
    tied: u64,
    tied_distinct: u64,
}

impl SilhouettePoint {
    /// The point, in the actual data's frame (a cloud sample projected onto the station plane).
    pub fn point(&self) -> [f64; 3] {
        self.point
    }
    /// `u = b · (x - p)` at the reported point, metres: the trim component (rounded evaluation).
    pub fn u(&self) -> f64 {
        self.u
    }
    /// The distance of the reported point from the station point (`hypot`, rounded; inclusion
    /// within the search distance was decided exactly).
    pub fn distance(&self) -> f64 {
        self.distance
    }
    /// `t · (x - p)` (rounded): for a cloud the distance the sample was moved by the projection;
    /// for a mesh the same expression at the reported cut point (zero up to the cut's rounding).
    pub fn plane_offset(&self) -> f64 {
        self.plane_offset
    }
    /// The triangle and cut point, or the sample.
    pub fn source(&self) -> SilhouetteSource {
        self.source
    }
    /// The slab half-width `w` the cloud was filtered with; `None` for a mesh (exact cut).
    pub fn slab_half_width(&self) -> Option<f64> {
        self.slab_half_width
    }
    /// Triangles with a cut point within the search distance, or samples within the search
    /// distance and the slab.
    pub fn qualifying(&self) -> u64 {
        self.qualifying
    }
    /// Other candidate points with exactly the same `u` (decided for the chosen one).
    pub fn tied(&self) -> u64 {
        self.tied
    }
    /// How many of the tied points are a different point.
    pub fn tied_distinct(&self) -> u64 {
        self.tied_distinct
    }
    /// Whether the chosen point is where a mesh cut leaves the search sphere, so the
    /// silhouette may lie beyond the search distance.
    ///
    /// A sufficient signal, not a necessary one: `false` does not prove that the silhouette lies
    /// within the search distance, because a cut can leave the sphere at a lower `u` while a
    /// vertex inside wins, and the cut may come back beyond the sphere with a larger `u`. Cloud
    /// hits never set it (a cloud has no cut to clip).
    pub fn search_limited(&self) -> bool {
        matches!(self.source, SilhouetteSource::Triangle { kind: CutKind::SearchBoundary, .. })
    }
}

enum Data {
    Mesh { corners: Vec<[[f64; 3]; 3]>, bvh: PrimitiveBvh },
    Cloud { points: PointBuffer, tree: PointTree, w: f64 },
}

/// The projected-silhouette method (`projected_silhouette`, D0): see the module documentation.
pub struct ProjectedSilhouette {
    search: f64,
    data: Data,
}

impl EdgeMethod for ProjectedSilhouette {
    const ID: &'static str = PROJECTED_SILHOUETTE;
    const DETERMINISM: Determinism = Determinism::D0;
    const VERSION: Option<&'static str> = Some(PROJECTED_SILHOUETTE_VERSION);
    const MAX_CANDIDATES: u64 = MAX_SILHOUETTE_CANDIDATES_PER_STATION;

    fn prepare(actual: &ActualView<'_>, params: &MethodParams) -> Result<Self, ExtractError> {
        if let Some((name, _)) = params.named().iter().find(|(n, _)| n != SLAB_HALF_WIDTH_M) {
            return Err(ExtractError::UnsupportedParam { method: Self::ID, name: name.clone() });
        }
        let w = params.get(SLAB_HALF_WIDTH_M);
        let data = match actual {
            ActualView::Mesh(mesh) => {
                if w.is_some() {
                    return Err(ExtractError::UnsupportedParam { method: Self::ID, name: SLAB_HALF_WIDTH_M.into() });
                }
                prepare_mesh(mesh)?
            }
            ActualView::Cloud(cloud) => {
                let refuse = |fault| ExtractError::MethodParam { method: Self::ID, name: SLAB_HALF_WIDTH_M, fault };
                let w = w.ok_or_else(|| refuse(MethodParamFault::Missing))?;
                let in_range = w > 0.0 && w <= COORD_LIMIT;
                if !in_range {
                    return Err(refuse(MethodParamFault::OutOfRange));
                }
                prepare_cloud(cloud, w)?
            }
        };
        Ok(ProjectedSilhouette { search: params.search(), data })
    }

    fn hit(&self, station: &Station, index: usize) -> Result<(HitOutcome, u64), ExtractError> {
        match &self.data {
            Data::Mesh { corners, bvh } => mesh_hit(corners, bvh, self.search, station, index),
            Data::Cloud { points, tree, w } => cloud_hit(points, tree, *w, self.search, station, index),
        }
    }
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
    let bvh = PrimitiveBvh::build_triangles(mesh.frame(), &corners, &payload, 1)
        .map_err(|err| ExtractError::Index { station: None, err })?;
    Ok(Data::Mesh { corners, bvh })
}

pub(crate) fn copy_column(col: &[f64]) -> Result<Vec<f64>, ExtractError> {
    let mut out = Vec::new();
    out.try_reserve_exact(col.len())
        .map_err(|_| ExtractError::AllocationFailed { bytes: bytes_of::<f64>(col.len()) })?;
    out.extend_from_slice(col);
    Ok(out)
}

fn prepare_cloud(cloud: &PointCloud, w: f64) -> Result<Data, ExtractError> {
    if cloud.is_empty() {
        return Err(ExtractError::EmptyActual);
    }
    let buf = cloud.buffer();
    let points = PointBuffer::new(copy_column(&buf.x)?, copy_column(&buf.y)?, copy_column(&buf.z)?);
    let tree = PointTree::build(&points, 1).map_err(|err| ExtractError::PointIndex { station: None, err })?;
    Ok(Data::Cloud { points, tree, w })
}

// ---------------------------------------------------------------- exact predicates

/// Whether `|x - p| <= s`, decided exactly; `None` on a non-finite input.
pub(crate) fn inside(x: [f64; 3], p: [f64; 3], s: f64) -> Option<bool> {
    let [x0, x1, x2] = x;
    let [p0, p1, p2] = p;
    let terms = [
        (x0, x0, false),
        (x0, p0, true),
        (x0, p0, true),
        (p0, p0, false),
        (x1, x1, false),
        (x1, p1, true),
        (x1, p1, true),
        (p1, p1, false),
        (x2, x2, false),
        (x2, p2, true),
        (x2, p2, true),
        (p2, p2, false),
        (s, s, true),
    ];
    Some(exact_sign(&terms)? != Ordering::Greater)
}

/// Whether `|t · (x - p)| <= w`, decided exactly; `None` on a non-finite input.
pub(crate) fn in_slab(t: [f64; 3], x: [f64; 3], p: [f64; 3], w: f64) -> Option<bool> {
    let [t0, t1, t2] = t;
    let [x0, x1, x2] = x;
    let [p0, p1, p2] = p;
    let slab = |negate_w: bool| {
        exact_sign(&[
            (t0, x0, false),
            (t1, x1, false),
            (t2, x2, false),
            (t0, p0, true),
            (t1, p1, true),
            (t2, p2, true),
            (w, 1.0, negate_w),
        ])
    };
    // t · (x - p) - w <= 0 and t · (x - p) + w >= 0.
    let above = slab(true)?;
    let below = slab(false)?;
    Some(above != Ordering::Greater && below != Ordering::Less)
}

// ---------------------------------------------------------------- the choice

/// A candidate point with its source.
pub(crate) type CutPt = ([f64; 3], CutKind);

struct Best {
    x: [f64; 3],
    source: SilhouetteSource,
    tied: u64,
    tied_distinct: u64,
}

/// Keeps the candidate with the largest `u = b · (x - p)`, compared exactly; the first one
/// wins a tie. `None` on a non-finite input.
fn consider(best: &mut Option<Best>, b: [f64; 3], x: [f64; 3], source: SilhouetteSource) -> Option<()> {
    match best {
        None => *best = Some(Best { x, source, tied: 0, tied_distinct: 0 }),
        Some(cur) => match plane_side(b, x, cur.x)? {
            Ordering::Greater => *cur = Best { x, source, tied: 0, tied_distinct: 0 },
            Ordering::Equal => {
                cur.tied = cur.tied.saturating_add(1);
                if x != cur.x {
                    cur.tied_distinct = cur.tied_distinct.saturating_add(1);
                }
            }
            Ordering::Less => {}
        },
    }
    Some(())
}

fn budget(index: usize, tested: u64) -> Result<(), ExtractError> {
    if tested > MAX_SILHOUETTE_CANDIDATES_PER_STATION {
        return Err(ExtractError::WorkBudget {
            station: index,
            candidates: tested,
            limit: MAX_SILHOUETTE_CANDIDATES_PER_STATION,
        });
    }
    Ok(())
}

fn finish(
    best: Best,
    station: &Station,
    index: usize,
    point: [f64; 3],
    slab_half_width: Option<f64>,
    plane_offset: f64,
    qualifying: u64,
) -> Result<HitOutcome, ExtractError> {
    let p = station.point();
    let u = dot(station.b(), sub(point, p));
    let d = distance(point, p).ok_or(ExtractError::NonFinite { station: index })?;
    let ok = u.is_finite() && plane_offset.is_finite() && point.iter().all(|c| c.is_finite());
    if !ok {
        return Err(ExtractError::NonFinite { station: index });
    }
    Ok(HitOutcome::Silhouette(SilhouettePoint {
        point,
        u,
        distance: d,
        plane_offset,
        source: best.source,
        slab_half_width,
        qualifying,
        tied: best.tied,
        tied_distinct: best.tied_distinct,
    }))
}

// ---------------------------------------------------------------- mesh

/// The cut of one triangle with the station plane.
pub(crate) enum Cut {
    Empty,
    Point(CutPt),
    Segment(CutPt, CutPt),
    /// All three corners on the plane: the three edges.
    Coplanar([CutPt; 3]),
}

/// The crossing of edge `a b` (corners strictly on opposite sides) with the plane.
fn crossing(t: [f64; 3], p: [f64; 3], a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    let da = dot(t, sub(a, p)).abs();
    let db = dot(t, sub(b, p)).abs();
    let den = da + db;
    if den > 0.0 && den.is_finite() {
        lerp(a, b, da / den)
    } else {
        lerp(a, b, 0.5)
    }
}

/// Corner index `k` as the `u8` a [`CutKind`] stores.
fn corner(k: usize) -> u8 {
    u8::try_from(k).unwrap_or(u8::MAX)
}

pub(crate) fn cut_triangle(t: [f64; 3], p: [f64; 3], tri: &[[f64; 3]; 3], index: usize) -> Result<Cut, ExtractError> {
    let nf = || ExtractError::NonFinite { station: index };
    let [a, b, c] = *tri;
    let sides =
        [plane_side(t, a, p).ok_or_else(nf)?, plane_side(t, b, p).ok_or_else(nf)?, plane_side(t, c, p).ok_or_else(nf)?];
    if sides.iter().all(|s| *s == Ordering::Equal) {
        return Ok(Cut::Coplanar([
            (a, CutKind::Vertex { corner: 0 }),
            (b, CutKind::Vertex { corner: 1 }),
            (c, CutKind::Vertex { corner: 2 }),
        ]));
    }
    let mut pts: [Option<CutPt>; 2] = [None, None];
    let mut n = 0usize;
    let mut push = |pt: CutPt| -> Result<(), ExtractError> {
        let slot = pts.get_mut(n).ok_or(ExtractError::Inconsistent)?;
        *slot = Some(pt);
        n += 1;
        Ok(())
    };
    let next = [(b, sides[1]), (c, sides[2]), (a, sides[0])];
    for (k, ((&x, &sx), &(y, sy))) in tri.iter().zip(sides.iter()).zip(next.iter()).enumerate() {
        if sx == Ordering::Equal {
            push((x, CutKind::Vertex { corner: corner(k) }))?;
        }
        let opposite = matches!((sx, sy), (Ordering::Less, Ordering::Greater) | (Ordering::Greater, Ordering::Less));
        if opposite {
            push((crossing(t, p, x, y), CutKind::Crossing { edge: corner(k) }))?;
        }
    }
    Ok(match pts {
        [None, _] => Cut::Empty,
        [Some(x), None] => Cut::Point(x),
        [Some(x), Some(y)] => Cut::Segment(x, y),
    })
}

/// The parameter in `[0, 1]` of the point of segment `a b` nearest `p` (rounded); `None` for a
/// segment whose squared length is not a positive finite number.
fn nearest_param(p: [f64; 3], a: [f64; 3], b: [f64; 3]) -> Option<f64> {
    let ab = sub(b, a);
    let len2 = dot(ab, ab);
    if len2 <= 0.0 || !len2.is_finite() {
        return None;
    }
    let l = dot(sub(p, a), ab) / len2;
    if !l.is_finite() {
        return None;
    }
    // Into [0, 1], in total order (no f64 min/max).
    Some(match (l.total_cmp(&0.0), l.total_cmp(&1.0)) {
        (Ordering::Greater, Ordering::Less) => l,
        (Ordering::Greater, _) => 1.0,
        _ => 0.0,
    })
}

/// The point of segment `a b` where it leaves the search sphere, by bisection on the parameter
/// from `l_in` (whose point `x_in` is inside) towards `l_out` (outside); always a point
/// verified inside. `None` on a non-finite input.
fn boundary(
    seg: ([f64; 3], [f64; 3]),
    sphere: ([f64; 3], f64),
    inner: (f64, [f64; 3]),
    mut l_out: f64,
) -> Option<[f64; 3]> {
    let (a, b) = seg;
    let (p, s) = sphere;
    let (mut l_in, mut x_in) = inner;
    for _ in 0..CLIP_STEPS {
        let mid = l_in + 0.5 * (l_out - l_in);
        if mid == l_in || mid == l_out {
            break;
        }
        let x = lerp(a, b, mid);
        if inside(x, p, s)? {
            l_in = mid;
            x_in = x;
        } else {
            l_out = mid;
        }
    }
    Some(x_in)
}

/// The part of segment `a b` within `s` of `p`: its end points (a clip point in place of an end
/// outside), in segment order. `None` on a non-finite input.
fn clip_segment(a: CutPt, b: CutPt, p: [f64; 3], s: f64) -> Option<[Option<CutPt>; 2]> {
    let (ia, ib) = (inside(a.0, p, s)?, inside(b.0, p, s)?);
    let seg = (a.0, b.0);
    let bound = |inner: (f64, [f64; 3]), l_out: f64| -> Option<CutPt> {
        Some((boundary(seg, (p, s), inner, l_out)?, CutKind::SearchBoundary))
    };
    Some(match (ia, ib) {
        (true, true) => [Some(a), Some(b)],
        (true, false) => [Some(a), Some(bound((0.0, a.0), 1.0)?)],
        (false, true) => [Some(bound((1.0, b.0), 0.0)?), Some(b)],
        (false, false) => {
            let Some(l0) = nearest_param(p, a.0, b.0) else { return Some([None, None]) };
            let x0 = lerp(a.0, b.0, l0);
            if !inside(x0, p, s)? {
                return Some([None, None]);
            }
            [Some(bound((l0, x0), 0.0)?), Some(bound((l0, x0), 1.0)?)]
        }
    })
}

fn mesh_hit(
    corners: &[[[f64; 3]; 3]],
    bvh: &PrimitiveBvh,
    s: f64,
    station: &Station,
    index: usize,
) -> Result<(HitOutcome, u64), ExtractError> {
    let p = station.point();
    let t = station.t();
    let b = station.b();
    let nf = || ExtractError::NonFinite { station: index };
    let candidates = bvh.sphere(p, s).map_err(|err| ExtractError::Index { station: Some(index), err })?;
    let tested = count_of(candidates.len());
    budget(index, tested)?;
    let mut best: Option<Best> = None;
    let (mut qualifying, mut beyond) = (0u64, 0u64);
    for &ti in &candidates {
        let tri = usize::try_from(ti).ok().and_then(|k| corners.get(k)).ok_or(ExtractError::Inconsistent)?;
        let mut found = false;
        let mut take = |pt: Option<CutPt>, best: &mut Option<Best>| -> Result<(), ExtractError> {
            if let Some((x, kind)) = pt {
                found = true;
                consider(best, b, x, SilhouetteSource::Triangle { triangle: ti, kind }).ok_or_else(nf)?;
            }
            Ok(())
        };
        match cut_triangle(t, p, tri, index)? {
            Cut::Empty => continue,
            Cut::Point(x) => {
                let keep = inside(x.0, p, s).ok_or_else(nf)?;
                take(keep.then_some(x), &mut best)?;
            }
            Cut::Segment(x, y) => {
                for pt in clip_segment(x, y, p, s).ok_or_else(nf)? {
                    take(pt, &mut best)?;
                }
            }
            Cut::Coplanar([x, y, z]) => {
                for (e0, e1) in [(x, y), (y, z), (z, x)] {
                    for pt in clip_segment(e0, e1, p, s).ok_or_else(nf)? {
                        take(pt, &mut best)?;
                    }
                }
            }
        }
        if found {
            qualifying = qualifying.saturating_add(1);
        } else {
            beyond = beyond.saturating_add(1);
        }
    }
    let outcome = match best {
        None => HitOutcome::NoMatch(NoMatchReason::NoCutWithinSearch { cut_beyond: beyond }),
        Some(bst) => {
            let x = bst.x;
            let offset = dot(t, sub(x, p));
            finish(bst, station, index, x, None, offset, qualifying)?
        }
    };
    Ok((outcome, tested))
}

// ---------------------------------------------------------------- cloud

fn cloud_hit(
    points: &PointBuffer,
    tree: &PointTree,
    w: f64,
    s: f64,
    station: &Station,
    index: usize,
) -> Result<(HitOutcome, u64), ExtractError> {
    let p = station.point();
    let t = station.t();
    let b = station.b();
    let nf = || ExtractError::NonFinite { station: index };
    let [p0, p1, p2] = p;
    // Rounded to nearest, so every coordinate within s of p's lies inside (module docs).
    let lo = [p0 - s, p1 - s, p2 - s];
    let hi = [p0 + s, p1 + s, p2 + s];
    let query = Aabb::new(lo, hi).map_err(|_| nf())?;
    let candidates =
        tree.in_box(points, &query).map_err(|err| ExtractError::PointIndex { station: Some(index), err })?;
    let tested = count_of(candidates.len());
    budget(index, tested)?;
    let mut best: Option<Best> = None;
    let (mut in_search, mut qualifying) = (0u64, 0u64);
    for &i in &candidates {
        let x = points.point(i).ok_or(ExtractError::Inconsistent)?;
        if !inside(x, p, s).ok_or_else(nf)? {
            continue;
        }
        in_search = in_search.saturating_add(1);
        if !in_slab(t, x, p, w).ok_or_else(nf)? {
            continue;
        }
        qualifying = qualifying.saturating_add(1);
        consider(&mut best, b, x, SilhouetteSource::Sample { sample: i }).ok_or_else(nf)?;
    }
    let outcome = match best {
        None => HitOutcome::NoMatch(NoMatchReason::NoSampleInSlab { in_search }),
        Some(bst) => {
            let x = bst.x;
            let offset = dot(t, sub(x, p));
            let mut proj = x;
            for (o, &tk) in proj.iter_mut().zip(t.iter()) {
                let step = offset * tk;
                *o -= step;
            }
            finish(bst, station, index, proj, Some(w), offset, qualifying)?
        }
    };
    Ok((outcome, tested))
}
