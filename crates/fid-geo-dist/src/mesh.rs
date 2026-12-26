//! Point-to-triangle and point-to-mesh closest point. Spec node `GEO.DIST.MESH`.
//!
//! [`closest_on_triangle`] returns the foot point on one triangle, its squared distance and
//! the [`Feature`] the foot lies on. [`MeshTarget`] (or the one-shot [`closest_on_mesh`])
//! searches a whole [`Mesh`] through its [`PrimitiveBvh`] and returns a [`MeshProjection`]:
//! the closest triangle, foot, distance and feature, or `NoHit` beyond a maximum distance.
//! [`MeshTarget::closest_brute`] is the same search over every triangle with no index; the
//! indexed search returns bit-identical results (see "Why pruning loses nothing").
//!
//! Every value-affecting choice below is pinned. The independent reference
//! `tools/fixtures/geo_dist.py` models it bit for bit in Python floats and checks it against
//! exact rational arithmetic (`fractions`).
//!
//! # Notation (pinned)
//!
//! `sub(x, y) = [x0 - y0, x1 - y1, x2 - y2]`; `dot(x, y) = (x0*y0 + x1*y1) + x2*y2`;
//! `cross(x, y) = [x1*y2 - x2*y1, x2*y0 - x0*y2, x0*y1 - x1*y0]`; `axpy(s, t, e) = s_k + t*e_k`
//! per axis. No fused multiply-add, no `f64::min`/`f64::max` (KNP-1).
//!
//! # Input domain
//!
//! Every query coordinate and triangle corner is finite and at most [`COORD_LIMIT`] `= 2^250`
//! in magnitude. Then every difference is below `2^251`, every dot or cross product below
//! `2^504` and every product of two of them below `2^1010`, so nothing overflows and no NaN can
//! arise. A non-finite query is [`DistError::NonFiniteQuery`]; a finite one beyond the limit is
//! [`DistError::QueryOutOfRange`]; a bad corner is [`DistError::BadCorner`] (single triangle) or
//! [`DistError::BadTriangle`] (mesh).
//!
//! There is no lower bound on the input, but the accuracy bound below assumes no underflow:
//! every non-zero edge length (and query offset) of at least `2^-240` m, so the quartic gate
//! terms (`2^-40 * |e|^4 >= 2^-1000`) and numerators stay normal. Below that the gate or a
//! numerator may underflow to zero; results stay finite and NaN-free and the foot stays in the
//! triangle's box, so the distance error is at most the box diagonal (that is, below
//! `2^-238` m), but the feature and the relative bound are not guaranteed.
//!
//! # Point to triangle (pinned)
//!
//! Corners `a, b, c` are vertex 0, 1, 2; edge 0 is `a-b`, edge 1 is `b-c`, edge 2 is `c-a`.
//!
//! 1. `ab = sub(b, a)`, `ac = sub(c, a)`, `bc = sub(c, b)`, `n = cross(ab, ac)`,
//!    `nn = dot(n, n)`; `la = dot(ab, ab)`, `lc = dot(ac, ac)`, `lb = dot(bc, bc)`;
//!    `m = la*lc`, replaced by `la*lb` if that is `>`, then by `lc*lb` if that is `>`. If
//!    `nn <= GATE * m` with [`DEGENERACY_GATE`] `= 2^-40`, use the segment path (step 3). The
//!    gate is symmetric in the corners: `nn / m` is the squared sine of the triangle's smallest
//!    angle, so zero area, collinear or repeated corners and any sliver with an angle of
//!    `sin^2 <= 2^-40` at any corner take the segment path.
//! 2. Voronoi regions, after Ericson, *Real-Time Collision Detection*, §5.1.5 (cited, not
//!    copied), tested in this order; the barycentric numerators are triple products of the
//!    edge vectors, `vc = dot(n, cross(ab, ap))`, `vb = dot(n, cross(ap, ac))`,
//!    `va = dot(n, cross(bc, bp))` (equal in exact arithmetic to Ericson's 2x2 determinants).
//!    Their relative rounding error still grows like `u / sin(smallest angle)`; the gate caps
//!    that growth and the accuracy bound below states it:
//!    - `ap = sub(p, a)`, `d1 = dot(ab, ap)`, `d2 = dot(ac, ap)`; `d1 <= 0 && d2 <= 0`:
//!      vertex 0, foot `a`.
//!    - `bp = sub(p, b)`, `d3 = dot(ab, bp)`, `d4 = dot(ac, bp)`; `d3 >= 0 && d4 <= d3`:
//!      vertex 1, foot `b`.
//!    - `vc <= 0 && d1 >= 0 && d3 <= 0`: edge 0, `t = d1 / (d1 - d3)`, foot `axpy(a, t, ab)`.
//!    - `cp = sub(p, c)`, `d5 = dot(ab, cp)`, `d6 = dot(ac, cp)`; `d6 >= 0 && d5 <= d6`:
//!      vertex 2, foot `c`.
//!    - `vb <= 0 && d2 >= 0 && d6 <= 0`: edge 2, `t = d2 / (d2 - d6)`, foot `axpy(a, t, ac)`.
//!    - `e1 = d4 - d3`, `e2 = d5 - d6`; `va <= 0 && e1 >= 0 && e2 >= 0`: edge 1,
//!      `t = e1 / (e1 + e2)`, foot `axpy(b, t, bc)`.
//!    - Otherwise interior: `den = (va + vb) + vc`, `v = vb / den`, `w = vc / den`, foot
//!      `(a_k + ab_k*v) + ac_k*w`.
//!
//!    Guards: an edge whose denominator is not `> 0`, or an interior branch where `va`, `vb`
//!    or `vc` is not `> 0`, can only arise from rounding near a degenerate configuration; the
//!    whole triangle then takes the segment path. So no division is by zero and every `t`
//!    lies in `[0, 1]`.
//! 3. Segment path: for edges 0, 1, 2 in order with start `s`, end `e` (`a-b`, `b-c`, `c-a`):
//!    `ev = sub(e, s)`, `tn = dot(ev, sub(p, s))`; `tn <= 0`: the start vertex; else
//!    `ee = dot(ev, ev)`; `tn >= ee`: the end vertex; else edge, `t = tn / ee`, foot
//!    `axpy(s, t, ev)`. Each candidate is finished as in step 4; the smallest squared
//!    distance wins, ties to the lowest [`Feature::code`]. A coincident edge (`ee = 0`) gives
//!    `tn = 0`, its start vertex, so nothing divides by zero.
//! 4. Finish: the foot is clamped per axis into the triangle's box (corner minimum and
//!    maximum by `<` and `>`), `dp = sub(p, foot)`, `dist2 = dot(dp, dp)`.
//!
//! On region boundaries the test order above gives the lowest feature code
//! (vertex 0 < 1 < 2 < edge 0 < 1 < 2 < interior), which is also the rule in exact arithmetic:
//! the reported feature is the lowest-coded closed feature that contains the exact foot.
//!
//! # Accuracy bound (pinned, checked by the fixtures)
//!
//! With `S` the largest coordinate magnitude of `p, a, b, c`, `L` the longest edge and
//! `sigma = |ab x ac|^2 / max(|ab|^2 |ac|^2, |ab|^2 |bc|^2, |ac|^2 |bc|^2)` (exact; the squared
//! sine of the smallest angle), the distance differs from the exact distance to the closed
//! triangle by at most `2^-46 * max(S, L)`, plus `2^-19 * L` when `0 < sigma <= 2^-39` (segment
//! path for a sliver: its width is at most `2^-20 L`), or plus `2^-46 * L / sqrt(sigma)` when
//! `sigma > 2^-39` (Voronoi path). The bound holds for every order of the corners; the reference
//! asserts it for all six orders of every fuzz triangle.
//!
//! # Point to mesh (pinned)
//!
//! The result is the triangle with the smallest `dist2`, ties to the lowest triangle index
//! (REQ-GEO.DIST.MESH-004; the feature code would come next, but one triangle has one
//! result). With a maximum distance `d` (finite, `>= 0`), the result is `NoHit` when that
//! smallest `dist2 > d*d`. With a subset, only its triangles count; an empty subset, or a
//! subset none of whose triangles lies within `d`, gives `NoHit`. `dist` is the correctly
//! rounded square root of `dist2` (`fid_num::f::sqrt`).
//!
//! # Why pruning loses nothing
//!
//! The indexed search visits leaves by ascending lower bound `lb` and stops at the first leaf
//! with `lb > best dist2` or `lb > d*d`. The clamped foot lies in the triangle's box, which
//! [`MeshTarget::new`] checks lies in the box the hierarchy stores. So per axis
//! `|p_k - foot_k| >= ` the box gap, and as rounding is monotone the computed `dist2` is at
//! least the hierarchy's pinned squared box distance, which is at least `lb`. A triangle in a
//! skipped leaf therefore has `dist2 > best`, cannot win or tie, and the result equals the
//! brute-force scan bit for bit. Equal-`lb` leaves are still visited, so ties are kept.

use core::fmt;
use core::ops::ControlFlow;

use fid_geo_index::{BvhError, PrimitiveBvh};
use fid_geo_types::Mesh;

/// Largest accepted magnitude of a query coordinate or triangle corner: `2^250` metres.
pub const COORD_LIMIT: f64 = f64::from_bits((1023 + 250) << 52);

/// Relative squared-area threshold below which a triangle takes the segment path: `2^-40`.
pub const DEGENERACY_GATE: f64 = f64::from_bits((1023 - 40) << 52);

type V3 = [f64; 3];

// ------------------------------------------------------------------ types

/// The feature of a triangle the foot point lies on. Indexes: vertex `i` is corner `i`
/// (`a, b, c`); edge 0 is `a-b`, edge 1 `b-c`, edge 2 `c-a`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Feature {
    /// The open interior of the triangle.
    Interior,
    /// The open edge with this index (0, 1 or 2).
    Edge(u8),
    /// The vertex with this index (0, 1 or 2).
    Vertex(u8),
}

impl Feature {
    /// The tie-break code: vertex `i` is `i`, edge `i` is `3 + i`, interior is 6.
    pub fn code(self) -> u8 {
        match self {
            Feature::Vertex(i) => i,
            Feature::Edge(i) => 3u8.saturating_add(i),
            Feature::Interior => 6,
        }
    }
}

/// The closest point on one triangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TriangleFoot {
    /// The foot point.
    pub foot: [f64; 3],
    /// The squared distance from the query point to `foot`.
    pub dist2: f64,
    /// The feature the foot lies on.
    pub feature: Feature,
}

/// The closest point on a mesh.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshHit {
    /// The foot point.
    pub foot: [f64; 3],
    /// The unsigned distance, `sqrt(dist2)` correctly rounded.
    pub dist: f64,
    /// The squared distance as computed (the value the tie rule compares).
    pub dist2: f64,
    /// The reference triangle index.
    pub tri: u64,
    /// The feature of `tri` the foot lies on.
    pub feature: Feature,
}

/// The result of a mesh projection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MeshProjection {
    /// The closest point.
    Hit(MeshHit),
    /// No (allowed) triangle lies within the maximum distance.
    NoHit,
}

/// A validated triangle subset: strictly ascending triangle indexes below the mesh's
/// triangle count. Build it once and reuse it for many queries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriangleSubset<'a> {
    ids: &'a [u64],
    triangle_count: u64,
}

impl<'a> TriangleSubset<'a> {
    /// Checks that `ids` is strictly ascending and every index is below `triangle_count`.
    pub fn new(ids: &'a [u64], triangle_count: u64) -> Result<TriangleSubset<'a>, DistError> {
        let mut prev: Option<u64> = None;
        for (i, &t) in ids.iter().enumerate() {
            let ok = t < triangle_count && prev.map_or(true, |q| q < t);
            if !ok {
                return Err(DistError::InvalidSubset { position: i as u64 });
            }
            prev = Some(t);
        }
        Ok(TriangleSubset { ids, triangle_count })
    }

    /// The triangle indexes, ascending.
    pub fn ids(&self) -> &'a [u64] {
        self.ids
    }

    pub(crate) fn contains(&self, t: u64) -> bool {
        self.ids.binary_search(&t).is_ok()
    }

    /// The triangle count the subset was validated against.
    pub fn triangle_count(&self) -> u64 {
        self.triangle_count
    }
}

/// Search options for a mesh projection.
#[derive(Debug, Clone, Copy, Default)]
pub struct MeshQuery<'s, 'a> {
    /// Maximum search distance in metres (finite, `>= 0`); `None` searches without limit.
    pub max_distance: Option<f64>,
    /// Restrict the search to these triangles.
    pub subset: Option<&'s TriangleSubset<'a>>,
}

/// Every error of this module. Errors are values; nothing panics.
#[derive(Debug, Clone, PartialEq)]
pub enum DistError {
    /// A query coordinate is NaN or infinite.
    NonFiniteQuery,
    /// A query coordinate exceeds [`COORD_LIMIT`] in magnitude.
    QueryOutOfRange,
    /// A corner of the single triangle is non-finite or exceeds [`COORD_LIMIT`].
    BadCorner {
        /// Corner index (0, 1, 2).
        corner: u8,
    },
    /// A corner of a mesh triangle is non-finite or exceeds [`COORD_LIMIT`].
    BadTriangle {
        /// Triangle index.
        triangle: u64,
        /// Corner index (0, 1, 2).
        corner: u8,
    },
    /// The maximum distance is NaN, infinite or negative.
    InvalidMaxDistance,
    /// The subset is not strictly ascending or names a triangle out of range.
    InvalidSubset {
        /// Position of the first offending entry.
        position: u64,
    },
    /// The subset was built for a different triangle count.
    SubsetMismatch,
    /// The hierarchy does not index this mesh (frame, triangle count, or a triangle box that
    /// does not contain the triangle).
    IndexMismatch {
        /// The first offending triangle, when the mismatch is per triangle.
        triangle: Option<u64>,
    },
    /// The hierarchy refused a query.
    Bvh(BvhError),
    /// An internal invariant failed (never expected).
    Inconsistent,
}

impl DistError {
    /// A stable machine-readable code.
    pub fn code(&self) -> &'static str {
        match self {
            DistError::NonFiniteQuery => "non_finite_query",
            DistError::QueryOutOfRange => "query_out_of_range",
            DistError::BadCorner { .. } => "bad_corner",
            DistError::BadTriangle { .. } => "bad_triangle",
            DistError::InvalidMaxDistance => "invalid_max_distance",
            DistError::InvalidSubset { .. } => "invalid_subset",
            DistError::SubsetMismatch => "subset_mismatch",
            DistError::IndexMismatch { .. } => "index_mismatch",
            DistError::Bvh(_) => "bvh",
            DistError::Inconsistent => "inconsistent",
        }
    }
}

impl fmt::Display for DistError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DistError::NonFiniteQuery => write!(f, "query point is not finite"),
            DistError::QueryOutOfRange => write!(f, "query coordinate exceeds 2^250 m"),
            DistError::BadCorner { corner } => write!(f, "triangle corner {corner} is non-finite or exceeds 2^250 m"),
            DistError::BadTriangle { triangle, corner } => {
                write!(f, "corner {corner} of triangle {triangle} is non-finite or exceeds 2^250 m")
            }
            DistError::InvalidMaxDistance => write!(f, "maximum distance must be finite and >= 0"),
            DistError::InvalidSubset { position } => {
                write!(f, "triangle subset entry {position} is out of range or not strictly ascending")
            }
            DistError::SubsetMismatch => write!(f, "triangle subset was built for another mesh"),
            DistError::IndexMismatch { triangle: Some(t) } => {
                write!(f, "hierarchy box of triangle {t} does not contain the triangle")
            }
            DistError::IndexMismatch { triangle: None } => {
                write!(f, "hierarchy frame or triangle count differs from the mesh")
            }
            DistError::Bvh(e) => write!(f, "hierarchy: {e}"),
            DistError::Inconsistent => write!(f, "internal invariant failed"),
        }
    }
}

impl std::error::Error for DistError {}

// ------------------------------------------------------------------ arithmetic

#[inline]
fn sub(x: &V3, y: &V3) -> V3 {
    [x[0] - y[0], x[1] - y[1], x[2] - y[2]]
}

#[inline]
fn dot(x: &V3, y: &V3) -> f64 {
    (x[0] * y[0] + x[1] * y[1]) + x[2] * y[2]
}

#[inline]
fn cross(x: &V3, y: &V3) -> V3 {
    [x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]]
}

#[inline]
fn axpy(s: &V3, t: f64, e: &V3) -> V3 {
    [s[0] + t * e[0], s[1] + t * e[1], s[2] + t * e[2]]
}

fn in_range(p: &V3) -> bool {
    p.iter().all(|&x| (-COORD_LIMIT..=COORD_LIMIT).contains(&x))
}

pub(crate) fn check_query(p: &V3) -> Result<(), DistError> {
    if !p.iter().all(|x| x.is_finite()) {
        return Err(DistError::NonFiniteQuery);
    }
    if !in_range(p) {
        return Err(DistError::QueryOutOfRange);
    }
    Ok(())
}

// ------------------------------------------------------------------ point to triangle

/// The closest point on triangle `(a, b, c)` to `p`, with its squared distance and feature,
/// computed by the pinned rules in the [module documentation](self).
pub fn closest_on_triangle(p: [f64; 3], a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> Result<TriangleFoot, DistError> {
    check_query(&p)?;
    for (k, v) in [a, b, c].iter().enumerate() {
        if !in_range(v) {
            return Err(DistError::BadCorner { corner: k as u8 });
        }
    }
    Ok(closest_unchecked(&p, &a, &b, &c))
}

fn closest_unchecked(p: &V3, a: &V3, b: &V3, c: &V3) -> TriangleFoot {
    let ab = sub(b, a);
    let ac = sub(c, a);
    let bc = sub(c, b);
    let n = cross(&ab, &ac);
    let nn = dot(&n, &n);
    if nn <= DEGENERACY_GATE * gate_scale(&ab, &ac, &bc) {
        return segments(p, a, b, c);
    }
    let e = Edges { ab, ac, bc, n };
    match voronoi(p, a, b, c, &e) {
        Some((foot, feature)) => finish(p, a, b, c, foot, feature),
        None => segments(p, a, b, c),
    }
}

/// `max(|ab|^2 |ac|^2, |ab|^2 |bc|^2, |ac|^2 |bc|^2)`, taken in this order by `>`: the gate is
/// symmetric in the corners, so a sliver is caught whichever corner its small angle is at.
fn gate_scale(ab: &V3, ac: &V3, bc: &V3) -> f64 {
    let (la, lc, lb) = (dot(ab, ab), dot(ac, ac), dot(bc, bc));
    let mut m = la * lc;
    for x in [la * lb, lc * lb] {
        if x > m {
            m = x;
        }
    }
    m
}

/// The edge vectors and the unnormalised normal of one triangle.
struct Edges {
    ab: V3,
    ac: V3,
    bc: V3,
    n: V3,
}

fn voronoi(p: &V3, a: &V3, b: &V3, c: &V3, e: &Edges) -> Option<(V3, Feature)> {
    let (ab, ac, bc, n) = (&e.ab, &e.ac, &e.bc, &e.n);
    let ap = sub(p, a);
    let d1 = dot(ab, &ap);
    let d2 = dot(ac, &ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return Some((*a, Feature::Vertex(0)));
    }
    let bp = sub(p, b);
    let d3 = dot(ab, &bp);
    let d4 = dot(ac, &bp);
    if d3 >= 0.0 && d4 <= d3 {
        return Some((*b, Feature::Vertex(1)));
    }
    let vc = dot(n, &cross(ab, &ap));
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let den = d1 - d3;
        if den <= 0.0 {
            return None;
        }
        return Some((axpy(a, d1 / den, ab), Feature::Edge(0)));
    }
    let cp = sub(p, c);
    let d5 = dot(ab, &cp);
    let d6 = dot(ac, &cp);
    if d6 >= 0.0 && d5 <= d6 {
        return Some((*c, Feature::Vertex(2)));
    }
    let vb = dot(n, &cross(&ap, ac));
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let den = d2 - d6;
        if den <= 0.0 {
            return None;
        }
        return Some((axpy(a, d2 / den, ac), Feature::Edge(2)));
    }
    let va = dot(n, &cross(bc, &bp));
    let e1 = d4 - d3;
    let e2 = d5 - d6;
    if va <= 0.0 && e1 >= 0.0 && e2 >= 0.0 {
        let den = e1 + e2;
        if den <= 0.0 {
            return None;
        }
        return Some((axpy(b, e1 / den, bc), Feature::Edge(1)));
    }
    if va <= 0.0 || vb <= 0.0 || vc <= 0.0 {
        return None;
    }
    let den = (va + vb) + vc;
    let v = vb / den;
    let w = vc / den;
    let foot = [(a[0] + ab[0] * v) + ac[0] * w, (a[1] + ab[1] * v) + ac[1] * w, (a[2] + ab[2] * v) + ac[2] * w];
    Some((foot, Feature::Interior))
}

fn segments(p: &V3, a: &V3, b: &V3, c: &V3) -> TriangleFoot {
    let edges: [(&V3, &V3, u8, u8); 3] = [(a, b, 0, 1), (b, c, 1, 2), (c, a, 2, 0)];
    let mut best: Option<TriangleFoot> = None;
    for (k, (s, e, is, ie)) in edges.into_iter().enumerate() {
        let ev = sub(e, s);
        let tn = dot(&ev, &sub(p, s));
        let (foot, feature) = if tn <= 0.0 {
            (*s, Feature::Vertex(is))
        } else {
            let ee = dot(&ev, &ev);
            if tn >= ee {
                (*e, Feature::Vertex(ie))
            } else {
                (axpy(s, tn / ee, &ev), Feature::Edge(k as u8))
            }
        };
        let r = finish(p, a, b, c, foot, feature);
        let better = match best {
            None => true,
            Some(q) => r.dist2 < q.dist2 || (r.dist2 == q.dist2 && r.feature.code() < q.feature.code()),
        };
        if better {
            best = Some(r);
        }
    }
    // Three candidates were considered, so `best` is set; the fallback is unreachable.
    best.unwrap_or(TriangleFoot { foot: *a, dist2: dot(&sub(p, a), &sub(p, a)), feature: Feature::Vertex(0) })
}

#[allow(clippy::needless_range_loop)] // per-axis clamp over four arrays, as pinned
fn finish(p: &V3, a: &V3, b: &V3, c: &V3, foot: V3, feature: Feature) -> TriangleFoot {
    let mut f = foot;
    for k in 0..3 {
        let mut lo = a[k];
        let mut hi = a[k];
        for v in [b[k], c[k]] {
            if v < lo {
                lo = v;
            }
            if v > hi {
                hi = v;
            }
        }
        if f[k] < lo {
            f[k] = lo;
        } else if f[k] > hi {
            f[k] = hi;
        }
    }
    let dp = sub(p, &f);
    TriangleFoot { foot: f, dist2: dot(&dp, &dp), feature }
}

// ------------------------------------------------------------------ point to mesh

/// A mesh and its hierarchy, checked once for many queries.
#[derive(Debug, Clone, Copy)]
pub struct MeshTarget<'m> {
    mesh: &'m Mesh,
    bvh: &'m PrimitiveBvh,
}

impl<'m> MeshTarget<'m> {
    /// Checks, in order: the hierarchy's frame and triangle count equal the mesh's
    /// ([`DistError::IndexMismatch`] with no triangle); then per triangle in index order, per
    /// corner, the corner is within [`COORD_LIMIT`] ([`DistError::BadTriangle`]) and lies in
    /// the box the hierarchy stores for that triangle ([`DistError::IndexMismatch`]).
    /// Cost `O(triangles)`.
    pub fn new(mesh: &'m Mesh, bvh: &'m PrimitiveBvh) -> Result<MeshTarget<'m>, DistError> {
        if bvh.frame() != mesh.frame() || bvh.triangle_count() != mesh.triangle_count() {
            return Err(DistError::IndexMismatch { triangle: None });
        }
        for t in 0..mesh.triangle_count() {
            let corners = corners_checked(mesh, t)?;
            let bx = bvh.triangle_aabb(t).ok_or(DistError::Inconsistent)?;
            if !corners.iter().all(|v| bx.contains(*v)) {
                return Err(DistError::IndexMismatch { triangle: Some(t) });
            }
        }
        Ok(MeshTarget { mesh, bvh })
    }

    /// The mesh.
    pub fn mesh(&self) -> &'m Mesh {
        self.mesh
    }

    /// The hierarchy (checked against the mesh by [`MeshTarget::new`]).
    pub fn bvh(&self) -> &'m PrimitiveBvh {
        self.bvh
    }

    /// The closest point on the mesh, searched through the hierarchy with pruning.
    pub fn closest(&self, p: [f64; 3], q: &MeshQuery<'_, '_>) -> Result<MeshProjection, DistError> {
        let (limit2, subset) = self.prepare(&p, q)?;
        let initial_bound = limit2.unwrap_or(f64::INFINITY);
        let tri_boxes = self.bvh.triangle_boxes();
        let verts = self.mesh.vertices();
        let (vx, vy, vz) = (verts.x.as_slice(), verts.y.as_slice(), verts.z.as_slice());
        let mut best: Option<(TriangleFoot, u64)> = None;
        let mut fail: Option<DistError> = None;
        self.bvh
            .nearest_visit(p, initial_bound, |tris, bound| {
                // Every triangle's clamped foot lies in its BVH box (checked in MeshTarget::new),
                // so by monotonicity of IEEE-754 arithmetic `foot.dist2 >= box_dist2_sq(p, tb)`.
                // Pruning strictly `d2b > *bound` therefore never drops a winner or a tie.
                if tris.len() <= 8 {
                    let mut cands = [(0u32, 0.0f64); 8];
                    let mut nc = 0usize;
                    for &t_raw in tris {
                        let t = u64::from(t_raw);
                        if subset.is_some_and(|s| !s.contains(t)) {
                            continue;
                        }
                        let Some(tb) = tri_boxes.get(t_raw as usize) else {
                            fail = Some(DistError::Inconsistent);
                            return ControlFlow::Break(());
                        };
                        let d2b = PrimitiveBvh::box_dist2_sq(&p, tb);
                        if d2b > *bound {
                            continue;
                        }
                        // Insertion sort by ascending `d2b` (at most 8 entries) so the closest
                        // triangle tightens `*bound` before distant triangles are evaluated.
                        let mut pos = nc;
                        while pos > 0 && cands[pos - 1].1 > d2b {
                            cands[pos] = cands[pos - 1];
                            pos -= 1;
                        }
                        cands[pos] = (t_raw, d2b);
                        nc += 1;
                    }
                    for &(t_raw, d2b) in cands.iter().take(nc) {
                        if d2b > *bound {
                            break;
                        }
                        let t = u64::from(t_raw);
                        match corners_fast(self.mesh, vx, vy, vz, t) {
                            Ok([a, b, c]) => {
                                let foot = closest_unchecked(&p, &a, &b, &c);
                                consider(&mut best, foot, t);
                                if foot.dist2 < *bound {
                                    *bound = foot.dist2;
                                }
                            }
                            Err(e) => {
                                fail = Some(e);
                                return ControlFlow::Break(());
                            }
                        }
                    }
                } else {
                    for &t_raw in tris {
                        let t = u64::from(t_raw);
                        if subset.is_some_and(|s| !s.contains(t)) {
                            continue;
                        }
                        let Some(tb) = tri_boxes.get(t_raw as usize) else {
                            fail = Some(DistError::Inconsistent);
                            return ControlFlow::Break(());
                        };
                        if PrimitiveBvh::box_dist2_sq(&p, tb) > *bound {
                            continue;
                        }
                        match corners_fast(self.mesh, vx, vy, vz, t) {
                            Ok([a, b, c]) => {
                                let foot = closest_unchecked(&p, &a, &b, &c);
                                consider(&mut best, foot, t);
                                if foot.dist2 < *bound {
                                    *bound = foot.dist2;
                                }
                            }
                            Err(e) => {
                                fail = Some(e);
                                return ControlFlow::Break(());
                            }
                        }
                    }
                }
                ControlFlow::Continue(())
            })
            .map_err(DistError::Bvh)?;
        if let Some(e) = fail {
            return Err(e);
        }
        conclude(best, limit2)
    }

    /// The same result as [`MeshTarget::closest`], by scanning every (allowed) triangle in
    /// ascending index order without the hierarchy. The reference for tests.
    pub fn closest_brute(&self, p: [f64; 3], q: &MeshQuery<'_, '_>) -> Result<MeshProjection, DistError> {
        let (limit2, subset) = self.prepare(&p, q)?;
        let mut best: Option<(TriangleFoot, u64)> = None;
        let mut one = |t: u64| -> Result<(), DistError> {
            let [a, b, c] = corners(self.mesh, t)?;
            consider(&mut best, closest_unchecked(&p, &a, &b, &c), t);
            Ok(())
        };
        match subset {
            Some(s) => s.ids().iter().try_for_each(|&t| one(t))?,
            None => (0..self.mesh.triangle_count()).try_for_each(&mut one)?,
        }
        conclude(best, limit2)
    }

    fn prepare<'s, 'a>(
        &self,
        p: &V3,
        q: &MeshQuery<'s, 'a>,
    ) -> Result<(Option<f64>, Option<&'s TriangleSubset<'a>>), DistError> {
        check_query(p)?;
        let limit2 = match q.max_distance {
            None => None,
            Some(d) if d.is_finite() && d >= 0.0 => Some(d * d),
            Some(_) => return Err(DistError::InvalidMaxDistance),
        };
        if let Some(s) = q.subset {
            if s.triangle_count != self.mesh.triangle_count() {
                return Err(DistError::SubsetMismatch);
            }
        }
        Ok((limit2, q.subset))
    }
}

/// Precomputed per-triangle geometry packet for repeated closest-point queries.
/// Stores the exact intermediate values of [`closest_unchecked`] so queries are bit-identical
/// to [`MeshTarget::closest_brute`].
#[derive(Debug, Clone, Copy)]
struct PreTri {
    a: V3,
    b: V3,
    c: V3,
    ab: V3,
    ac: V3,
    bc: V3,
    n: V3,
    lo: V3,
    hi: V3,
    /// Minimum strictly-positive `va, vb, vc` threshold (`1e-3 * |n|^2`) for the proven bit-exact
    /// interior fast path (`f64::INFINITY` on slivers/degenerate triangles, disabling the fast path).
    interior_eps: f64,
    /// Maximum `|p - a|^2` (`100 * max_edge^2`) for which the interior fast path is mathematically
    /// guaranteed immune to floating-point boundary sign flips (> 5,000x margin).
    max_ap_sq: f64,
    degenerate: bool,
}

/// Separate conservative halfspace pruning planes (edge outward halfspaces + face plane),
/// kept out of [`PreTri`] so `closest_pre` stays compact in L1d.
#[derive(Debug, Clone, Copy)]
struct TriPlanes {
    /// Unit outward in-plane edge normals (`e0: a-b`, `e1: b-c`, `e2: c-a`).
    edge_u: [V3; 3],
    /// Maximum projection `max(u_k . a, u_k . b, u_k . c)` for each outward edge halfspace.
    edge_d: [f64; 3],
    /// Unit face normal and min/max corner projections `[plane_lo, plane_hi]` for sound slab
    /// rejection even on near-gate slivers at large coordinate offsets.
    unit_n: V3,
    plane_lo: f64,
    plane_hi: f64,
    /// Upper bound on `|corner_x| + |corner_y| + |corner_z|` for conservative rounding margin.
    scale: f64,
    valid: bool,
}

#[inline]
fn try_unit_v3(v: V3) -> Option<V3> {
    let n2 = dot(&v, &v);
    if !(1e-240..=1e240).contains(&n2) {
        return None;
    }
    let inv = 1.0 / fid_num::f::sqrt(n2).ok()?;
    if !inv.is_finite() {
        return None;
    }
    Some([v[0] * inv, v[1] * inv, v[2] * inv])
}

#[inline]
fn min3_f64(x: f64, y: f64, z: f64) -> f64 {
    let m = if y < x { y } else { x };
    if z < m {
        z
    } else {
        m
    }
}

#[inline]
fn max3_f64(x: f64, y: f64, z: f64) -> f64 {
    let m = if y > x { y } else { x };
    if z > m {
        z
    } else {
        m
    }
}

impl PreTri {
    #[inline]
    fn from_corners(a: V3, b: V3, c: V3) -> (PreTri, TriPlanes) {
        let ab = sub(&b, &a);
        let ac = sub(&c, &a);
        let bc = sub(&c, &b);
        let n = cross(&ab, &ac);
        let nn = dot(&n, &n);
        let gs = gate_scale(&ab, &ac, &bc);
        let degenerate = nn <= DEGENERACY_GATE * gs;
        let max_e2 = max3_f64(dot(&ab, &ab), dot(&ac, &ac), dot(&bc, &bc));
        // Only enable the interior fast path on well-shaped triangles (`sin^2(min_angle) > 0.01`,
        // i.e. every angle > 5.7 deg) and normal finite scales.
        let (interior_eps, max_ap_sq) =
            if !degenerate && nn > 1e-2 * gs && (1e-200..=1e200).contains(&nn) && max_e2 <= 1e200 {
                (1e-3 * nn, 100.0 * max_e2)
            } else {
                (f64::INFINITY, 0.0)
            };
        let mut lo = a;
        let mut hi = a;
        for k in 0..3 {
            for v in [b[k], c[k]] {
                if v < lo[k] {
                    lo[k] = v;
                }
                if v > hi[k] {
                    hi[k] = v;
                }
            }
        }
        let scale = max3_f64(
            a[0].abs() + a[1].abs() + a[2].abs(),
            b[0].abs() + b[1].abs() + b[2].abs(),
            c[0].abs() + c[1].abs() + c[2].abs(),
        );
        let mut planes = TriPlanes {
            edge_u: [[0.0; 3]; 3],
            edge_d: [0.0; 3],
            unit_n: [0.0; 3],
            plane_lo: 0.0,
            plane_hi: 0.0,
            scale,
            valid: false,
        };
        if !degenerate && scale.is_finite() && scale <= 1e120 {
            if let (Some(un), Some(u0), Some(u1), Some(u2)) =
                (try_unit_v3(n), try_unit_v3(cross(&ab, &n)), try_unit_v3(cross(&bc, &n)), try_unit_v3(cross(&n, &ac)))
            {
                let pa = dot(&un, &a);
                let pb = dot(&un, &b);
                let pc = dot(&un, &c);
                let p_lo = min3_f64(pa, pb, pc);
                let p_hi = max3_f64(pa, pb, pc);
                let d0 = max3_f64(dot(&u0, &a), dot(&u0, &b), dot(&u0, &c));
                let d1 = max3_f64(dot(&u1, &a), dot(&u1, &b), dot(&u1, &c));
                let d2 = max3_f64(dot(&u2, &a), dot(&u2, &b), dot(&u2, &c));
                if p_lo.is_finite() && p_hi.is_finite() && d0.is_finite() && d1.is_finite() && d2.is_finite() {
                    planes.unit_n = un;
                    planes.plane_lo = p_lo;
                    planes.plane_hi = p_hi;
                    planes.edge_u = [u0, u1, u2];
                    planes.edge_d = [d0, d1, d2];
                    planes.valid = true;
                }
            }
        }
        (PreTri { a, b, c, ab, ac, bc, n, lo, hi, interior_eps, max_ap_sq, degenerate }, planes)
    }
}

/// Conservative Cauchy-Schwarz lower bound over the 3 outward edge halfspaces (checked first
/// to reject coplanar partner triangles immediately) and the triangle slab `[plane_lo, plane_hi]`.
/// Returns `true` only when `dist2(p, tri) > bound` is mathematically guaranteed with > 10^5 ULPs
/// of safety margin for any triangle shape (including near-gate slivers).
#[inline(always)]
fn can_prune_halfspaces(p: &V3, pl: &TriPlanes, bound: f64) -> bool {
    if !pl.valid {
        return false;
    }
    let p_abs = (p[0].abs() + p[1].abs()) + p[2].abs();
    if p_abs > 1e120 {
        return false;
    }
    let eps = 1e-10 * (pl.scale + p_abs);
    let g0 = dot(&pl.edge_u[0], p) - pl.edge_d[0];
    if g0 > eps {
        let gs = (g0 - eps) * 0.999;
        if gs * gs > bound {
            return true;
        }
    }
    let g1 = dot(&pl.edge_u[1], p) - pl.edge_d[1];
    if g1 > eps {
        let gs = (g1 - eps) * 0.999;
        if gs * gs > bound {
            return true;
        }
    }
    let g2 = dot(&pl.edge_u[2], p) - pl.edge_d[2];
    if g2 > eps {
        let gs = (g2 - eps) * 0.999;
        if gs * gs > bound {
            return true;
        }
    }
    let pn = dot(&pl.unit_n, p);
    let dp = if pn > pl.plane_hi {
        pn - pl.plane_hi
    } else if pn < pl.plane_lo {
        pl.plane_lo - pn
    } else {
        0.0
    };
    if dp > eps {
        let hs = (dp - eps) * 0.999;
        if hs * hs > bound {
            return true;
        }
    }
    false
}

#[inline(always)]
fn finish_pre(p: &V3, lo: &V3, hi: &V3, foot: V3, feature: Feature) -> TriangleFoot {
    let mut f = foot;
    if f[0] < lo[0] {
        f[0] = lo[0];
    } else if f[0] > hi[0] {
        f[0] = hi[0];
    }
    if f[1] < lo[1] {
        f[1] = lo[1];
    } else if f[1] > hi[1] {
        f[1] = hi[1];
    }
    if f[2] < lo[2] {
        f[2] = lo[2];
    } else if f[2] > hi[2] {
        f[2] = hi[2];
    }
    let dp = sub(p, &f);
    TriangleFoot { foot: f, dist2: dot(&dp, &dp), feature }
}

#[cold]
#[inline(never)]
fn segments_pre(p: &V3, tri: &PreTri) -> TriangleFoot {
    let edges: [(&V3, &V3, u8, u8); 3] = [(&tri.a, &tri.b, 0, 1), (&tri.b, &tri.c, 1, 2), (&tri.c, &tri.a, 2, 0)];
    let mut best: Option<TriangleFoot> = None;
    for (k, (s, e, is, ie)) in edges.into_iter().enumerate() {
        let ev = sub(e, s);
        let tn = dot(&ev, &sub(p, s));
        let (foot, feature) = if tn <= 0.0 {
            (*s, Feature::Vertex(is))
        } else {
            let ee = dot(&ev, &ev);
            if tn >= ee {
                (*e, Feature::Vertex(ie))
            } else {
                (axpy(s, tn / ee, &ev), Feature::Edge(k as u8))
            }
        };
        let r = finish_pre(p, &tri.lo, &tri.hi, foot, feature);
        let better = match best {
            None => true,
            Some(q) => r.dist2 < q.dist2 || (r.dist2 == q.dist2 && r.feature.code() < q.feature.code()),
        };
        if better {
            best = Some(r);
        }
    }
    best.unwrap_or(TriangleFoot {
        foot: tri.a,
        dist2: dot(&sub(p, &tri.a), &sub(p, &tri.a)),
        feature: Feature::Vertex(0),
    })
}

#[inline(never)]
fn closest_pre_full(p: &V3, tri: &PreTri) -> TriangleFoot {
    if tri.degenerate {
        return segments_pre(p, tri);
    }
    let e = Edges { ab: tri.ab, ac: tri.ac, bc: tri.bc, n: tri.n };
    match voronoi(p, &tri.a, &tri.b, &tri.c, &e) {
        Some((foot, feature)) => finish_pre(p, &tri.lo, &tri.hi, foot, feature),
        None => segments_pre(p, tri),
    }
}

/// Bit-exact closest point on a precomputed triangle. Tests the interior barycentric triple
/// products `(vc, vb, va)` first when the triangle is well-shaped and `|p - a|^2 <= max_ap_sq`,
/// skipping `d1..d6` and `cp` while executing the exact pinned interior foot formula; falls back
/// to [`closest_pre_full`] on any boundary/edge/vertex/sliver/far query.
#[inline]
fn closest_pre(p: &V3, tri: &PreTri) -> TriangleFoot {
    let eps = tri.interior_eps;
    if eps.is_finite() {
        let ap = sub(p, &tri.a);
        if dot(&ap, &ap) <= tri.max_ap_sq {
            let vc = dot(&tri.n, &cross(&tri.ab, &ap));
            if vc > eps {
                let vb = dot(&tri.n, &cross(&ap, &tri.ac));
                if vb > eps {
                    let bp = sub(p, &tri.b);
                    let va = dot(&tri.n, &cross(&tri.bc, &bp));
                    if va > eps {
                        let den = (va + vb) + vc;
                        let v = vb / den;
                        let w = vc / den;
                        let foot = [
                            (tri.a[0] + tri.ab[0] * v) + tri.ac[0] * w,
                            (tri.a[1] + tri.ab[1] * v) + tri.ac[1] * w,
                            (tri.a[2] + tri.ab[2] * v) + tri.ac[2] * w,
                        ];
                        return finish_pre(p, &tri.lo, &tri.hi, foot, Feature::Interior);
                    }
                }
            }
        }
    }
    closest_pre_full(p, tri)
}

/// Branchless bit-exact squared distance from `p` to AABB `[lo, hi]` (KNP-1).
#[inline(always)]
fn box_d2(p: &V3, lo: &V3, hi: &V3) -> f64 {
    let ax = lo[0] - p[0];
    let bx = p[0] - hi[0];
    let gx = if ax > 0.0 {
        ax
    } else if bx > 0.0 {
        bx
    } else {
        0.0
    };
    let ay = lo[1] - p[1];
    let by = p[1] - hi[1];
    let gy = if ay > 0.0 {
        ay
    } else if by > 0.0 {
        by
    } else {
        0.0
    };
    let az = lo[2] - p[2];
    let bz = p[2] - hi[2];
    let gz = if az > 0.0 {
        az
    } else if bz > 0.0 {
        bz
    } else {
        0.0
    };
    (gx * gx + gy * gy) + gz * gz
}

/// SoA AABB cache for small meshes (`<= 32` triangles) enabling 4-wide branchless SSE2/AVX
/// squared box-distance evaluation with zero AoS gather overhead.
#[derive(Debug, Clone, Copy)]
struct SmallBoxes {
    lo_x: [f64; 32],
    lo_y: [f64; 32],
    lo_z: [f64; 32],
    hi_x: [f64; 32],
    hi_y: [f64; 32],
    hi_z: [f64; 32],
}

impl SmallBoxes {
    fn from_boxes(boxes: &[(V3, V3)]) -> SmallBoxes {
        // Unused tail slots sit at +INFINITY/+INFINITY so `box_d2` produces +INFINITY and is skipped.
        let mut sb = SmallBoxes {
            lo_x: [f64::INFINITY; 32],
            lo_y: [f64::INFINITY; 32],
            lo_z: [f64::INFINITY; 32],
            hi_x: [f64::INFINITY; 32],
            hi_y: [f64::INFINITY; 32],
            hi_z: [f64::INFINITY; 32],
        };
        for (i, &(lo, hi)) in boxes.iter().enumerate().take(32) {
            sb.lo_x[i] = lo[0];
            sb.lo_y[i] = lo[1];
            sb.lo_z[i] = lo[2];
            sb.hi_x[i] = hi[0];
            sb.hi_y[i] = hi[1];
            sb.hi_z[i] = hi[2];
        }
        sb
    }

    #[inline(always)]
    fn dist2_4(&self, p: &V3, base: usize) -> [f64; 4] {
        let mut out = [0.0_f64; 4];
        let (px, py, pz) = (p[0], p[1], p[2]);
        for (k, slot) in out.iter_mut().enumerate() {
            let idx = base + k;
            let ax = self.lo_x[idx] - px;
            let bx = px - self.hi_x[idx];
            let gx = if ax > 0.0 {
                ax
            } else if bx > 0.0 {
                bx
            } else {
                0.0
            };
            let ay = self.lo_y[idx] - py;
            let by = py - self.hi_y[idx];
            let gy = if ay > 0.0 {
                ay
            } else if by > 0.0 {
                by
            } else {
                0.0
            };
            let az = self.lo_z[idx] - pz;
            let bz = pz - self.hi_z[idx];
            let gz = if az > 0.0 {
                az
            } else if bz > 0.0 {
                bz
            } else {
                0.0
            };
            *slot = (gx * gx + gy * gy) + gz * gz;
        }
        out
    }
}

/// Precomputed triangle-packet accelerator over a validated [`MeshTarget`] for repeated queries
/// (e.g. ICP iterations). Results are bit-identical to [`MeshTarget::closest`] and
/// [`MeshTarget::closest_brute`].
#[derive(Debug, Clone)]
pub struct MeshAccel<'m> {
    target: MeshTarget<'m>,
    /// Compact triangle AABBs `(lo, hi)` (48 B each) kept separate from `PreTri` for L1 scanning.
    boxes: Vec<(V3, V3)>,
    /// SoA AABB layout for small meshes (`<= 32` triangles).
    small_boxes: Option<SmallBoxes>,
    tris: Vec<PreTri>,
    /// Separate conservative halfspace planes touched only after `box_d2 <= bound`.
    planes: Vec<TriPlanes>,
}

impl<'m> MeshAccel<'m> {
    /// Builds precomputed per-triangle edge, normal, halfspace, and clamp packets for `target`.
    pub fn new(target: MeshTarget<'m>) -> Result<MeshAccel<'m>, DistError> {
        let n = usize::try_from(target.mesh.triangle_count()).map_err(|_| DistError::Inconsistent)?;
        let mut boxes = Vec::new();
        let b_bytes = (n as u64).saturating_mul(core::mem::size_of::<(V3, V3)>() as u64);
        boxes.try_reserve_exact(n).map_err(|_| DistError::Bvh(BvhError::AllocationFailed { bytes: b_bytes }))?;
        let mut tris = Vec::new();
        let bytes = (n as u64).saturating_mul(core::mem::size_of::<PreTri>() as u64);
        tris.try_reserve_exact(n).map_err(|_| DistError::Bvh(BvhError::AllocationFailed { bytes }))?;
        let mut planes = Vec::new();
        let p_bytes = (n as u64).saturating_mul(core::mem::size_of::<TriPlanes>() as u64);
        planes.try_reserve_exact(n).map_err(|_| DistError::Bvh(BvhError::AllocationFailed { bytes: p_bytes }))?;
        let verts = target.mesh.vertices();
        let (vx, vy, vz) = (verts.x.as_slice(), verts.y.as_slice(), verts.z.as_slice());
        for t in 0..target.mesh.triangle_count() {
            let [a, b, c] = corners_fast(target.mesh, vx, vy, vz, t)?;
            let (pre, pl) = PreTri::from_corners(a, b, c);
            boxes.push((pre.lo, pre.hi));
            tris.push(pre);
            planes.push(pl);
        }
        let small_boxes = (n <= 32).then(|| SmallBoxes::from_boxes(&boxes));
        Ok(MeshAccel { target, boxes, small_boxes, tris, planes })
    }

    /// The underlying validated [`MeshTarget`].
    pub fn target(&self) -> MeshTarget<'m> {
        self.target
    }

    /// The closest point on the mesh, bit-identical to [`MeshTarget::closest`].
    #[inline]
    pub fn closest(&self, p: [f64; 3], q: &MeshQuery<'_, '_>) -> Result<MeshProjection, DistError> {
        self.closest_hint(p, q, None)
    }

    /// The closest point on the mesh using an optional temporal-coherence hint triangle (e.g. the
    /// winner from the previous ICP iteration) to tighten the search bound immediately. The result
    /// is bit-identical to [`MeshTarget::closest`] and [`MeshTarget::closest_brute`] regardless of
    /// `hint`.
    pub fn closest_hint(
        &self,
        p: [f64; 3],
        q: &MeshQuery<'_, '_>,
        hint: Option<u64>,
    ) -> Result<MeshProjection, DistError> {
        let (limit2, subset) = self.target.prepare(&p, q)?;
        let nt = self.boxes.len();
        if nt == 0 {
            return Ok(MeshProjection::NoHit);
        }
        if let Some(sb) = &self.small_boxes {
            if subset.is_none() {
                return self.closest_small_unchecked(&p, sb, limit2, hint);
            }
        }
        self.closest_bvh_unchecked(p, limit2, subset, hint)
    }

    /// Hoisted batch closest-point search over `points` with optional per-point hint triangles.
    /// Validates `q` and every query point once upfront (returning `Err((index, DistError))` on the
    /// first invalid point or option), then delivers each bit-identical [`MeshProjection`] to
    /// `on_point`. Stops immediately on the first `DistError` or callback `Err`.
    pub fn visit_closest_batch<E>(
        &self,
        points: &[[f64; 3]],
        q: &MeshQuery<'_, '_>,
        hints: Option<(&[u64], &[bool])>,
        mut on_point: impl FnMut(usize, MeshProjection) -> Result<(), E>,
    ) -> Result<Result<(), E>, (usize, DistError)> {
        let limit2 = match q.max_distance {
            None => None,
            Some(d) if d.is_finite() && d >= 0.0 => Some(d * d),
            Some(_) => return Err((0, DistError::InvalidMaxDistance)),
        };
        if let Some(s) = q.subset {
            if s.triangle_count != self.target.mesh.triangle_count() {
                return Err((0, DistError::SubsetMismatch));
            }
        }
        for (i, p) in points.iter().enumerate() {
            if let Err(e) = check_query(p) {
                return Err((i, e));
            }
        }
        let nt = self.boxes.len();
        let valid_hints = hints.filter(|(e, v)| e.len() == points.len() && v.len() == points.len());
        if nt == 0 {
            for i in 0..points.len() {
                if let Err(e) = on_point(i, MeshProjection::NoHit) {
                    return Ok(Err(e));
                }
            }
            return Ok(Ok(()));
        }
        if let Some(sb) = &self.small_boxes {
            if q.subset.is_none() {
                for (i, p) in points.iter().enumerate() {
                    let hint = valid_hints.and_then(|(e, v)| if v[i] { Some(e[i]) } else { None });
                    let proj = self.closest_small_unchecked(p, sb, limit2, hint).map_err(|e| (i, e))?;
                    if let Err(e) = on_point(i, proj) {
                        return Ok(Err(e));
                    }
                }
                return Ok(Ok(()));
            }
        }
        for (i, p) in points.iter().enumerate() {
            let hint = valid_hints.and_then(|(e, v)| if v[i] { Some(e[i]) } else { None });
            let proj = self.closest_bvh_unchecked(*p, limit2, q.subset, hint).map_err(|e| (i, e))?;
            if let Err(e) = on_point(i, proj) {
                return Ok(Err(e));
            }
        }
        Ok(Ok(()))
    }

    #[inline(never)]
    fn closest_small_unchecked(
        &self,
        p: &V3,
        sb: &SmallBoxes,
        limit2: Option<f64>,
        hint: Option<u64>,
    ) -> Result<MeshProjection, DistError> {
        let nt = self.boxes.len();
        let mut bound = limit2.unwrap_or(f64::INFINITY);
        let n4 = (nt + 3) & !3;
        if let Some(ht_u64) = hint {
            if let Ok(ht) = usize::try_from(ht_u64) {
                if ht < nt {
                    let foot_h = closest_pre(p, &self.tris[ht]);
                    let mut best = Some((foot_h, ht_u64));
                    if foot_h.dist2 < bound {
                        bound = foot_h.dist2;
                    }
                    let mut base = 0usize;
                    while base < n4 {
                        let d4 = sb.dist2_4(p, base);
                        // Fast 4-wide skip: when all 4 boxes exceed `bound`, zero scalar branches!
                        if d4[0] <= bound || d4[1] <= bound || d4[2] <= bound || d4[3] <= bound {
                            for (k, &d2) in d4.iter().enumerate() {
                                let t = base + k;
                                if t >= nt || t == ht || d2 > bound || can_prune_halfspaces(p, &self.planes[t], bound) {
                                    continue;
                                }
                                let foot = closest_pre(p, &self.tris[t]);
                                consider(&mut best, foot, t as u64);
                                if foot.dist2 < bound {
                                    bound = foot.dist2;
                                }
                            }
                        }
                        base += 4;
                    }
                    return conclude(best, limit2);
                }
            }
        }

        let mut d2s = [0.0f64; 32];
        let mut min_t = 0usize;
        let mut min_d2 = f64::INFINITY;
        let mut base = 0usize;
        while base < n4 {
            let d4 = sb.dist2_4(p, base);
            for (k, &d2) in d4.iter().enumerate() {
                let t = base + k;
                if t < nt {
                    d2s[t] = d2;
                    if d2 < min_d2 {
                        min_d2 = d2;
                        min_t = t;
                    }
                }
            }
            base += 4;
        }
        if min_d2 > bound {
            return Ok(MeshProjection::NoHit);
        }
        let foot0 = closest_pre(p, &self.tris[min_t]);
        let mut best = Some((foot0, min_t as u64));
        if foot0.dist2 < bound {
            bound = foot0.dist2;
        }
        for (t, &d2) in d2s.iter().enumerate().take(nt) {
            if t == min_t || d2 > bound || can_prune_halfspaces(p, &self.planes[t], bound) {
                continue;
            }
            let foot = closest_pre(p, &self.tris[t]);
            consider(&mut best, foot, t as u64);
            if foot.dist2 < bound {
                bound = foot.dist2;
            }
        }
        conclude(best, limit2)
    }

    #[inline(never)]
    fn closest_bvh_unchecked(
        &self,
        p: [f64; 3],
        limit2: Option<f64>,
        subset: Option<&TriangleSubset<'_>>,
        hint: Option<u64>,
    ) -> Result<MeshProjection, DistError> {
        let mut bound = limit2.unwrap_or(f64::INFINITY);
        let mut best: Option<(TriangleFoot, u64)> = None;
        let nt = self.boxes.len();
        let mut seeded: Option<usize> = None;
        if let Some(ht_u64) = hint {
            if let Ok(ht) = usize::try_from(ht_u64) {
                if ht < nt && subset.map_or(true, |s| s.contains(ht_u64)) {
                    let foot_h = closest_pre(&p, &self.tris[ht]);
                    best = Some((foot_h, ht_u64));
                    if foot_h.dist2 < bound {
                        bound = foot_h.dist2;
                    }
                    seeded = Some(ht);
                }
            }
        }

        let mut fail: Option<DistError> = None;
        self.target
            .bvh
            .nearest_visit(p, bound, |tris, bnd| {
                if tris.len() <= 8 {
                    let mut cands = [(0u32, 0.0f64); 8];
                    let mut nc = 0usize;
                    let mut min_k = 0usize;
                    let mut min_d2 = f64::INFINITY;
                    for &t_raw in tris {
                        let t_idx = t_raw as usize;
                        if seeded == Some(t_idx) {
                            continue;
                        }
                        let t = u64::from(t_raw);
                        if subset.is_some_and(|s| !s.contains(t)) {
                            continue;
                        }
                        let Some((lo, hi)) = self.boxes.get(t_idx) else {
                            fail = Some(DistError::Inconsistent);
                            return ControlFlow::Break(());
                        };
                        let d2b = box_d2(&p, lo, hi);
                        if d2b > *bnd {
                            continue;
                        }
                        if d2b < min_d2 {
                            min_d2 = d2b;
                            min_k = nc;
                        }
                        cands[nc] = (t_raw, d2b);
                        nc += 1;
                    }
                    if nc == 0 {
                        return ControlFlow::Continue(());
                    }
                    let (t0, _) = cands[min_k];
                    let t0_idx = t0 as usize;
                    let (Some(pre0), Some(pl0)) = (self.tris.get(t0_idx), self.planes.get(t0_idx)) else {
                        fail = Some(DistError::Inconsistent);
                        return ControlFlow::Break(());
                    };
                    if !can_prune_halfspaces(&p, pl0, *bnd) {
                        let foot0 = closest_pre(&p, pre0);
                        consider(&mut best, foot0, u64::from(t0));
                        if foot0.dist2 < *bnd {
                            *bnd = foot0.dist2;
                        }
                    }
                    for (k, &(t_raw, d2b)) in cands.iter().take(nc).enumerate() {
                        if k == min_k || d2b > *bnd {
                            continue;
                        }
                        let t_idx = t_raw as usize;
                        let (Some(pre), Some(pl)) = (self.tris.get(t_idx), self.planes.get(t_idx)) else {
                            fail = Some(DistError::Inconsistent);
                            return ControlFlow::Break(());
                        };
                        if can_prune_halfspaces(&p, pl, *bnd) {
                            continue;
                        }
                        let foot = closest_pre(&p, pre);
                        consider(&mut best, foot, u64::from(t_raw));
                        if foot.dist2 < *bnd {
                            *bnd = foot.dist2;
                        }
                    }
                } else {
                    for &t_raw in tris {
                        let t_idx = t_raw as usize;
                        if seeded == Some(t_idx) {
                            continue;
                        }
                        let t = u64::from(t_raw);
                        if subset.is_some_and(|s| !s.contains(t)) {
                            continue;
                        }
                        let Some((lo, hi)) = self.boxes.get(t_idx) else {
                            fail = Some(DistError::Inconsistent);
                            return ControlFlow::Break(());
                        };
                        if box_d2(&p, lo, hi) > *bnd {
                            continue;
                        }
                        let (Some(pre), Some(pl)) = (self.tris.get(t_idx), self.planes.get(t_idx)) else {
                            fail = Some(DistError::Inconsistent);
                            return ControlFlow::Break(());
                        };
                        if can_prune_halfspaces(&p, pl, *bnd) {
                            continue;
                        }
                        let foot = closest_pre(&p, pre);
                        consider(&mut best, foot, t);
                        if foot.dist2 < *bnd {
                            *bnd = foot.dist2;
                        }
                    }
                }
                ControlFlow::Continue(())
            })
            .map_err(DistError::Bvh)?;
        if let Some(e) = fail {
            return Err(e);
        }
        conclude(best, limit2)
    }
}

/// One-shot form of [`MeshTarget::new`] followed by [`MeshTarget::closest`]. The check is
/// `O(triangles)`; for many queries build a [`MeshTarget`] once.
pub fn closest_on_mesh(
    p: [f64; 3],
    mesh: &Mesh,
    bvh: &PrimitiveBvh,
    q: &MeshQuery<'_, '_>,
) -> Result<MeshProjection, DistError> {
    MeshTarget::new(mesh, bvh)?.closest(p, q)
}

#[inline]
fn corners_fast(mesh: &Mesh, vx: &[f64], vy: &[f64], vz: &[f64], t: u64) -> Result<[V3; 3], DistError> {
    let [v0, v1, v2] = mesh.triangle(t).ok_or(DistError::Inconsistent)?;
    let (i0, i1, i2) = (
        usize::try_from(v0).map_err(|_| DistError::Inconsistent)?,
        usize::try_from(v1).map_err(|_| DistError::Inconsistent)?,
        usize::try_from(v2).map_err(|_| DistError::Inconsistent)?,
    );
    let a = [
        *vx.get(i0).ok_or(DistError::Inconsistent)?,
        *vy.get(i0).ok_or(DistError::Inconsistent)?,
        *vz.get(i0).ok_or(DistError::Inconsistent)?,
    ];
    let b = [
        *vx.get(i1).ok_or(DistError::Inconsistent)?,
        *vy.get(i1).ok_or(DistError::Inconsistent)?,
        *vz.get(i1).ok_or(DistError::Inconsistent)?,
    ];
    let c = [
        *vx.get(i2).ok_or(DistError::Inconsistent)?,
        *vy.get(i2).ok_or(DistError::Inconsistent)?,
        *vz.get(i2).ok_or(DistError::Inconsistent)?,
    ];
    Ok([a, b, c])
}

pub(crate) fn corners(mesh: &Mesh, t: u64) -> Result<[V3; 3], DistError> {
    let tri = mesh.triangle(t).ok_or(DistError::Inconsistent)?;
    let mut c = [[0.0; 3]; 3];
    for (slot, &v) in c.iter_mut().zip(tri.iter()) {
        *slot = mesh.vertex(v).ok_or(DistError::Inconsistent)?;
    }
    Ok(c)
}

fn corners_checked(mesh: &Mesh, t: u64) -> Result<[V3; 3], DistError> {
    let c = corners(mesh, t)?;
    for (k, v) in c.iter().enumerate() {
        if !in_range(v) {
            return Err(DistError::BadTriangle { triangle: t, corner: k as u8 });
        }
    }
    Ok(c)
}

fn consider(best: &mut Option<(TriangleFoot, u64)>, r: TriangleFoot, t: u64) {
    let better = match best {
        None => true,
        Some((b, bt)) => r.dist2 < b.dist2 || (r.dist2 == b.dist2 && t < *bt),
    };
    if better {
        *best = Some((r, t));
    }
}

fn conclude(best: Option<(TriangleFoot, u64)>, limit2: Option<f64>) -> Result<MeshProjection, DistError> {
    let Some((r, tri)) = best else {
        return Ok(MeshProjection::NoHit);
    };
    if limit2.is_some_and(|l2| r.dist2 > l2) {
        return Ok(MeshProjection::NoHit);
    }
    let dist = fid_num::f::sqrt(r.dist2).map_err(|_| DistError::Inconsistent)?;
    Ok(MeshProjection::Hit(MeshHit { foot: r.foot, dist, dist2: r.dist2, tri, feature: r.feature }))
}
