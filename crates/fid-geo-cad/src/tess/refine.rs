//! Refinement of a face mesh to a tolerance. Spec node `GEO.CAD.TESS.REFINE`.
//!
//! [`refine_face`] takes the mesh of [`mesh_face`](super::face::mesh_face) and inserts points of the exact
//! surface until every triangle meets a chordal and an angular tolerance. The boundary stays as it is,
//! because the face beside it has the same segments.
//!
//! # Pinned rules
//!
//! 1. **Error of a triangle.** The surface is evaluated at eleven barycentric points of the triangle in the
//!    parameter chart ([`PATTERN`]): the centroid, the middles of the three edges, and seven points of the
//!    inside. The chordal error is the largest distance of these points from the plane of the triangle, and that
//!    of the middle of a boundary edge from that edge, along the normal of the surface. The
//!    angular error is the largest angle between the normal of the triangle and that of the surface at its
//!    three corners and at the centroid; a corner where the surface has no normal (the pole of a sphere) is
//!    left out. A triangle without an area in space has infinite errors, but one whose boundary edge is a
//!    pole: nothing of the surface is missing there.
//!    On a B-spline surface the chordal error also counts the *probes* of the triangle, up to
//!    [`PROBES_PER_SPAN`] places in every knot span and direction: a detail that is as small as one span
//!    can lie between the eleven points of a large triangle.
//! 2. **Order.** The error of a triangle over its tolerance, the larger of the two, decides: the largest
//!    first, and of equal ones the triangle that was made first. A triangle counts as made anew when a
//!    corner of it changes.
//! 3. **Point.** The sample with the largest distance is inserted by the constrained Delaunay insertion of
//!    GEO.CAD.TESS.FACE. A sample on a boundary edge is never taken. Where no other sample is off the
//!    plane by more than a thousandth of the tolerance, the triangle is too large for its angle only, and
//!    the middle of its longest inner edge is taken.
//!    A point can also make things worse: a triangle beside a boundary edge becomes narrower with it and may be
//!    turned more, and that edge is never split. So it is computed first which triangles beside the boundary a
//!    point would make. Where one of them would be turned more than the tolerance allows and more than the
//!    triangle that is beside that edge now, the point does harm, and the middle of the longest inner edge is tried. If that
//!    does harm too nothing is inserted; only a triangle above the chordal tolerance gets the one of the two
//!    that does less.
//! 4. **What cannot be refined.** Beside a boundary edge a triangle is never nearer to the surface than the
//!    middle of that edge, and never turned less than half of the angle between the normals at its ends.
//!    Where that is the larger part of its error, only a split of the edge would help; and beside an edge
//!    that is above the chordal tolerance itself, narrower triangles are turned more and not less. A triangle where no
//!    point can be inserted, or that is thinner than [`SHORTEST`] of the tolerance, does not become better
//!    either. They stay, and the face is reported.
//! 5. **End.** Every triangle is measured once more. A face above one of the tolerances is a
//!    [`FaceTolerance`] with what was achieved; its mesh is the refined one all the same, since a face that
//!    is a little too coarse can be used and a hole cannot.
//!
//! # Determinism (D0, KNP-1)
//!
//! As GEO.CAD.TESS.FACE: one operation at a time, exact predicates, `atan2` and `hypot` of `fid_num`, and
//! an order that depends on the errors and the numbers of the triangles only.

use core::cmp::Ordering;
use core::fmt;
use std::collections::{BTreeMap, BinaryHeap};

use super::cut::Chart;
use super::edge::angle;
use super::face::{abs, cross, dot3, eval1, norm3, sub3, Cdt, FaceMesh, VertexRef, DEFAULT_MAX_WORK, NONE};
use super::predicates::orient;
use crate::topo::model::{Body, FaceIx, Sense, TopologyId};
use crate::topo::pcurve::{floor, larger, Surf};

/// Triangles of one face at most, by default: 2 million (REQ-004).
pub const DEFAULT_MAX_TRIS_FACE: usize = 2_000_000;
/// A triangle that is thinner than this part of the chordal tolerance is not refined: its normal says nothing
/// about the surface any more.
pub const SHORTEST: f64 = 0.01;

/// Probes of a B-spline surface in each knot span and direction, at most; as many as its degree if that is less.
pub const PROBES_PER_SPAN: usize = 3;
/// Above this number of probes there are fewer in each span, but never less than one.
const MANY_PROBES: usize = 1_000_000;

const THIRD: f64 = 1.0 / 3.0;
/// The samples of a triangle as weights of its corners: the middles of the edges opposite the corners, the
/// centroid, and seven points of the inside.
pub const PATTERN: [[f64; 3]; 11] = [
    [0.0, 0.5, 0.5],
    [0.5, 0.0, 0.5],
    [0.5, 0.5, 0.0],
    [THIRD, THIRD, THIRD],
    [0.6875, 0.15625, 0.15625],
    [0.15625, 0.6875, 0.15625],
    [0.15625, 0.15625, 0.6875],
    [0.5, 0.25, 0.25],
    [0.25, 0.5, 0.25],
    [0.25, 0.25, 0.5],
    [0.375, 0.375, 0.25],
];

/// The tolerances and the bounds of [`refine_face`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RefineParams {
    /// Largest distance between a triangle and the surface, metres.
    pub chordal_m: f64,
    /// Largest angle between the normals of a triangle and of the surface, radians.
    pub angular_rad: f64,
    /// No point is inserted above this number of triangles. A mesh that has more to begin with stays.
    pub max_tris_face: usize,
    /// Bound on the work of the triangulation, as in GEO.CAD.TESS.FACE.
    pub max_work: u64,
}

impl RefineParams {
    /// These tolerances with the default bounds.
    pub fn new(chordal_m: f64, angular_rad: f64) -> RefineParams {
        RefineParams { chordal_m, angular_rad, max_tris_face: DEFAULT_MAX_TRIS_FACE, max_work: DEFAULT_MAX_WORK }
    }

    fn are_sound(&self) -> bool {
        self.chordal_m.is_finite() && self.chordal_m > 0.0 && self.angular_rad.is_finite() && self.angular_rad > 0.0
    }
}

/// What the refinement of a face reached.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RefineReport {
    /// Points inserted.
    pub inserted: usize,
    /// The largest chordal error of a triangle, metres.
    pub achieved_chordal_m: f64,
    /// The largest angular error of a triangle, radians.
    pub achieved_angular_rad: f64,
}

/// Why a face is not within its tolerances.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToleranceCause {
    /// A tolerance is not a positive number: nothing was refined.
    Params,
    /// The face is not of this body, or its surface cannot be evaluated.
    Surface,
    /// The bound on triangles or on work was reached.
    Limit,
    /// Only a split of a boundary segment, or none at all, would make a triangle better.
    Boundary,
}

/// A face that is not within its tolerances (REQ-004).
#[derive(Debug, Clone, PartialEq)]
pub struct FaceTolerance {
    pub face: FaceIx,
    pub id: TopologyId,
    pub cause: ToleranceCause,
    pub report: RefineReport,
}

impl fmt::Display for FaceTolerance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "FaceTolerance: face {:?}: {:?}, achieved {} m and {} rad",
            self.id, self.cause, self.report.achieved_chordal_m, self.report.achieved_angular_rad
        )
    }
}
impl core::error::Error for FaceTolerance {}

/// The errors of one triangle and the points that could make it better.
struct Measure {
    chordal_m: f64,
    angular_rad: f64,
    /// Places in the chart, the best first; none where no point may be inserted.
    points: [Option<[f64; 2]>; 2],
}

/// A place of the surface that a triangle has to come near to: in the chart and in space.
struct Probe {
    at: [f64; 2],
    xyz: [f64; 3],
}

/// The places along one direction of a B-spline surface between `lo` and `hi`: `per` in each knot span, in
/// every period.
fn along(knots: &[f64], (start, end): (f64, f64), period: Option<f64>, [lo, hi]: [f64; 2], per: usize) -> Vec<f64> {
    let mut out = Vec::new();
    let first = period.map_or(0.0, |p| floor((lo - start) / p));
    let last = period.map_or(0.0, |p| floor((hi - start) / p));
    let mut turn = first;
    // A face covers two periods at most; the bound only makes an end certain.
    while turn <= last && turn < first + 4.0 {
        let shift = turn * period.unwrap_or(0.0);
        for pair in knots.windows(2) {
            let (a, b) = (larger(pair[0], start), if pair[1] < end { pair[1] } else { end });
            if a < b {
                let step = (b - a) / per as f64;
                let place = |i: usize| (a + (i as f64 + 0.5) * step) + shift;
                out.extend((0..per).map(place).filter(|x| *x > lo && *x < hi));
            }
        }
        turn += 1.0;
    }
    out
}

/// A triangle in the queue: its error over the tolerance, when it was made, and its place.
struct Task {
    error: f64,
    made: u64,
    tri: u32,
}
impl PartialEq for Task {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Task {}
impl PartialOrd for Task {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Task {
    fn cmp(&self, other: &Self) -> Ordering {
        // The heap gives the largest: the largest error, and then the triangle that was made first.
        self.error.total_cmp(&other.error).then(other.made.cmp(&self.made))
    }
}

struct Work<'a> {
    cdt: Cdt,
    surf: Surf<'a>,
    /// The power-of-two factors of the chart.
    metric: [f64; 2],
    /// Of each vertex: its place in space, and the normal of the surface where it has one.
    xyz: Vec<[f64; 3]>,
    normal: Vec<Option<[f64; 3]>>,
    params: RefineParams,
    made: Vec<u64>,
    count: u64,
    heap: BinaryHeap<Task>,
    probes: Vec<Probe>,
    /// Of each triangle, the probes in it; one on an edge belongs to one of the two.
    probes_of: Vec<Vec<u32>>,
}

impl Work<'_> {
    /// Lays the probes of a B-spline surface over the mesh.
    fn lay_probes(&mut self) -> Option<()> {
        self.probes_of = vec![Vec::new(); self.cdt.tri.len()];
        let Surf::N(n) = self.surf else { return Some(()) };
        let mut span = [[f64::INFINITY, f64::NEG_INFINITY]; 2];
        for p in &self.cdt.pts {
            for ([lo, hi], x) in span.iter_mut().zip(self.uv(*p)) {
                *lo = if x < *lo { x } else { *lo };
                *hi = larger(*hi, x);
            }
        }
        let (du, dv) = n.domain();
        let [pu, pv] = self.surf.periods();
        let lines = |most: usize| {
            let per = |degree: usize| degree.clamp(1, most);
            let us = along(n.knots_u().as_slice(), du, pu, span[0], per(n.degree_u()));
            let vs = along(n.knots_v().as_slice(), dv, pv, span[1], per(n.degree_v()));
            (us, vs)
        };
        let mut most = PROBES_PER_SPAN;
        let (mut us, mut vs) = lines(most);
        while most > 1 && us.len().saturating_mul(vs.len()) > MANY_PROBES {
            most -= 1;
            (us, vs) = lines(most);
        }
        us.iter_mut().for_each(|u| *u *= self.metric[0]);
        vs.iter_mut().for_each(|v| *v *= self.metric[1]);
        let mut taken = vec![false; us.len().checked_mul(vs.len())?];
        for (t, x) in self.cdt.tri.iter().enumerate() {
            let [a, b, c] = x.map(|v| self.cdt.pts.get(v as usize).copied());
            let corners = [a?, b?, c?];
            let low = corners.iter().fold(f64::INFINITY, |m, p| if p[1] < m { p[1] } else { m });
            let high = corners.iter().fold(f64::NEG_INFINITY, |m, p| larger(m, p[1]));
            let rows = vs.partition_point(|v| *v < low)..vs.partition_point(|v| *v <= high);
            for row in rows {
                let v = *vs.get(row)?;
                // Where the line of this row crosses the edges; one place more on each side for the rounding.
                let mut cut = [f64::INFINITY, f64::NEG_INFINITY];
                for k in 0..3 {
                    let (p, q) = (corners[k], corners[(k + 1) % 3]);
                    if (p[1] <= v && v <= q[1]) || (q[1] <= v && v <= p[1]) {
                        let ends = if p[1] == q[1] {
                            [p[0], q[0]]
                        } else {
                            [p[0] + (v - p[1]) / (q[1] - p[1]) * (q[0] - p[0]); 2]
                        };
                        for u in ends {
                            cut[0] = if u < cut[0] { u } else { cut[0] };
                            cut[1] = larger(cut[1], u);
                        }
                    }
                }
                let from = us.partition_point(|u| *u < cut[0]).saturating_sub(1);
                let to = (us.partition_point(|u| *u <= cut[1]) + 1).min(us.len());
                for col in from..to {
                    let at = [*us.get(col)?, v];
                    let seen = taken.get_mut(row * us.len() + col)?;
                    if *seen || !within(corners, at)? {
                        continue;
                    }
                    *seen = true;
                    let xyz = self.surf.point(self.uv(at)).ok()?;
                    if !xyz.iter().all(|c| c.is_finite()) {
                        return None;
                    }
                    self.probes_of.get_mut(t)?.push(u32::try_from(self.probes.len()).ok()?);
                    self.probes.push(Probe { at, xyz });
                }
            }
        }
        Some(())
    }

    /// Gives the probes of the triangles around a new point to those that have them now.
    fn share_probes(&mut self, around: &[u32]) -> Option<()> {
        self.probes_of.resize(self.cdt.tri.len(), Vec::new());
        let mut all = Vec::new();
        for &t in around {
            all.append(self.probes_of.get_mut(t as usize)?);
        }
        all.sort_unstable();
        for i in all {
            let at = self.probes.get(i as usize)?.at;
            for &t in around {
                let [a, b, c] = self.cdt.t(t).ok()?.map(|v| self.cdt.pts.get(v as usize).copied());
                if within([a?, b?, c?], at)? {
                    self.probes_of.get_mut(t as usize)?.push(i);
                    break;
                }
            }
        }
        Some(())
    }

    fn uv(&self, at: [f64; 2]) -> [f64; 2] {
        [at[0] / self.metric[0], at[1] / self.metric[1]]
    }

    fn mix(corners: [[f64; 2]; 3], w: [f64; 3]) -> [f64; 2] {
        let [a, b, c] = corners;
        [(w[0] * a[0] + w[1] * b[0]) + w[2] * c[0], (w[0] * a[1] + w[1] * b[1]) + w[2] * c[1]]
    }

    /// The unit normal of the surface, in the direction of the chart.
    fn surface_normal(&self, uv: [f64; 2]) -> Option<[f64; 3]> {
        let (_, su, sv) = eval1(self.surf, uv).ok()?;
        let n = cross(su, sv);
        let (len, a, b) = (norm3(n)?, norm3(su)?, norm3(sv)?);
        // Where the lines of one parameter meet in a point there is no normal, but for rounding.
        (len > 1e-9 * (a * b) && len > 0.0).then(|| n.map(|x| x / len))
    }

    /// The largest angle between a triangle and the surface at its corners and at its middle; infinite for one
    /// without an area.
    fn turned(&self, x: [u32; 3]) -> Option<f64> {
        let mut flat = [[0.0; 2]; 3];
        let mut space = [[0.0; 3]; 3];
        for ((f, s), &v) in flat.iter_mut().zip(&mut space).zip(&x) {
            *f = *self.cdt.pts.get(v as usize)?;
            *s = *self.xyz.get(v as usize)?;
        }
        let [ab, ac, bc] = [sub3(space[1], space[0]), sub3(space[2], space[0]), sub3(space[2], space[1])];
        let longest = larger(norm3(ab)?, larger(norm3(ac)?, norm3(bc)?));
        let n = cross(ab, ac);
        let area = norm3(n)?;
        if area.is_nan() || area <= 1e-12 * (longest * longest) {
            return Some(f64::INFINITY);
        }
        let unit = n.map(|c| c / area);
        let mut most = 0.0;
        for v in x {
            if let Some(surface) = self.normal.get(v as usize)? {
                most = larger(most, angle(unit, *surface));
            }
        }
        if let Some(surface) = self.surface_normal(self.uv(Self::mix(flat, [THIRD; 3]))) {
            most = larger(most, angle(unit, surface));
        }
        Some(most)
    }

    /// The triangle has a boundary edge that is one point of the surface.
    fn at_pole(&self, x: [u32; 3], nbr: [u32; 3], flat: [[f64; 2]; 3], space: [[f64; 3]; 3]) -> bool {
        (0..3).any(|k| {
            let (i, j) = ((k + 1) % 3, (k + 2) % 3);
            let same = nbr[k] == NONE && x[i] != x[j] && space[i] == space[j];
            let middle = PATTERN.get(k).map(|w| self.surf.point(self.uv(Self::mix(flat, *w))));
            let off = middle.and_then(|p| norm3(sub3(p.ok()?, space[i])));
            same && off.is_some_and(|d| d <= 0.001 * self.params.chordal_m || d <= 1e-9)
        })
    }

    fn measure(&self, tri: u32) -> Option<Measure> {
        let x = self.cdt.tri.get(tri as usize)?;
        let nbr = self.cdt.nbr.get(tri as usize)?;
        let mut flat = [[0.0; 2]; 3];
        let mut space = [[0.0; 3]; 3];
        for ((f, s), &v) in flat.iter_mut().zip(&mut space).zip(x) {
            *f = *self.cdt.pts.get(v as usize)?;
            *s = *self.xyz.get(v as usize)?;
        }
        let edge = |k: usize| norm3(sub3(space[(k + 2) % 3], space[(k + 1) % 3])).unwrap_or(0.0);
        let sides = [edge(0), edge(1), edge(2)];
        let longest = larger(sides[0], larger(sides[1], sides[2]));
        let n = cross(sub3(space[1], space[0]), sub3(space[2], space[0]));
        let area = norm3(n)?;
        if self.at_pole(*x, *nbr, flat, space) {
            return Some(Measure { chordal_m: 0.0, angular_rad: 0.0, points: [None; 2] });
        }
        // The longest edge that is no boundary, for a triangle that is flat enough and turned too much.
        let inner = (0..3).filter(|&k| nbr[k] != NONE);
        let longest_inner = inner.fold(None, |best: Option<usize>, k| match best {
            Some(b) if sides[b] >= sides[k] => best,
            _ => Some(k),
        });
        let split = longest_inner.and_then(|k| PATTERN.get(k)).map(|w| Self::mix(flat, *w));
        // Thinner than that in the chart it is a splinter along an edge, and halving it only makes more of
        // them. In space it can look sound: it stands across the surface then.
        let [a, b, c] = flat;
        let across = abs((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]));
        let least = SHORTEST * self.params.chordal_m;
        let short = !(area > least * longest && across > least * longest);
        if area.is_nan() || area <= 1e-12 * (longest * longest) {
            let points = [split.filter(|_| !short), None];
            return Some(Measure { chordal_m: f64::INFINITY, angular_rad: f64::INFINITY, points });
        }
        let unit = n.map(|c| c / area);
        let mut chordal_m = 0.0;
        let (mut most, mut point) = (0.001 * self.params.chordal_m, None);
        // How far the boundary edges themselves are off, whatever plane goes through them: nothing inside
        // changes that.
        let mut fixed_m = 0.0;
        for (k, &w) in PATTERN.iter().enumerate() {
            let at = Self::mix(flat, w);
            let uv = self.uv(at);
            let p = self.surf.point(uv).ok()?;
            let off = abs(dot3(sub3(p, space[0]), unit));
            if !off.is_finite() {
                return None;
            }
            chordal_m = larger(chordal_m, off);
            if k < 3 && nbr[k] == NONE {
                let (a, b) = (space[(k + 1) % 3], space[(k + 2) % 3]);
                // Out of the surface only: a boundary edge at a pole has its middle beside it in the chart.
                let (e, d) = (sub3(b, a), sub3(p, a));
                let along = if sides[k] > 0.0 { dot3(d, e) / dot3(e, e) } else { 0.0 };
                let from = [d[0] - along * e[0], d[1] - along * e[1], d[2] - along * e[2]];
                let out = self.surface_normal(uv).map_or(0.0, |n| abs(dot3(from, n)));
                fixed_m = larger(fixed_m, out);
                // A narrow triangle beside a coarse edge can stand so that its plane hides that.
                chordal_m = larger(chordal_m, fixed_m);
            } else if off > most {
                (most, point) = (off, Some(at));
            }
        }
        for &i in self.probes_of.get(tri as usize)? {
            let probe = self.probes.get(i as usize)?;
            let off = abs(dot3(sub3(probe.xyz, space[0]), unit));
            chordal_m = larger(chordal_m, off);
            if off > most {
                let mut inside = true;
                for k in (0..3).filter(|&k| nbr[k] == NONE) {
                    inside &= orient(flat[(k + 1) % 3], flat[(k + 2) % 3], probe.at)? == Ordering::Greater;
                }
                if inside {
                    (most, point) = (off, Some(probe.at));
                }
            }
        }
        let angular_rad = self.turned(*x)?;
        // The normals at the two ends of an edge are both met only up to half of the angle between them.
        let mut fixed_rad = 0.0;
        for k in (0..3).filter(|&k| nbr[k] == NONE) {
            let end = |i: usize| self.normal.get(x[(k + i) % 3] as usize).copied().flatten();
            if let (Some(a), Some(b)) = (end(1), end(2)) {
                fixed_rad = larger(fixed_rad, 0.5 * angle(a, b));
            }
        }
        let far = most > self.params.chordal_m && (fixed_m <= self.params.chordal_m || most > 1.5 * fixed_m);
        // Beside an edge that is off itself a triangle is turned the more the narrower it is.
        let turned = angular_rad > self.params.angular_rad
            && fixed_rad < self.params.angular_rad
            && fixed_m <= self.params.chordal_m;
        let points = match (short, far, turned) {
            (true, ..) | (_, false, false) => [None; 2],
            // Turned and off: where it is off the most. Turned only: the longest inner edge is halved.
            _ => [point, split],
        };
        Some(Measure { chordal_m, angular_rad, points })
    }

    /// The error of a triangle over its tolerance.
    fn excess(&self, m: &Measure) -> f64 {
        larger(m.chordal_m / self.params.chordal_m, m.angular_rad / self.params.angular_rad)
    }

    /// Numbers a triangle anew and puts it into the queue if it is not good enough.
    fn renew(&mut self, tri: u32) -> Option<()> {
        self.count += 1;
        let made = self.count;
        if self.made.len() < self.cdt.tri.len() {
            self.made.resize(self.cdt.tri.len(), 0);
        }
        *self.made.get_mut(tri as usize)? = made;
        let m = self.measure(tri)?;
        let error = self.excess(&m);
        if error > 1.0 && m.points.iter().any(Option::is_some) {
            self.heap.push(Task { error, made, tri });
        }
        Some(())
    }

    /// The harm that a new point `v`, which is the last one, does at the boundary: the largest angle of a triangle
    /// that it would make beside a boundary edge, of those above the tolerance and turned more than the
    /// triangle that is beside that edge now. Zero without any.
    fn harm(&self, tri: u32, v: u32) -> Option<f64> {
        // The triangles whose circle holds the point, starting from the one that it is in.
        let mut hole = vec![tri];
        let mut most = 0.0;
        let mut i = 0;
        while let Some(&t) = hole.get(i) {
            i += 1;
            let (x, nbr) = (self.cdt.t(t).ok()?, self.cdt.nb(t).ok()?);
            for k in 0..3 {
                let n = nbr[k];
                if n == NONE {
                    let after = self.turned([x[(k + 1) % 3], x[(k + 2) % 3], v])?;
                    if after > larger(self.params.angular_rad, self.turned(x)?) {
                        most = larger(most, after);
                    }
                } else if !hole.contains(&n) {
                    let [a, b, c] = self.cdt.t(n).ok()?;
                    if self.cdt.incircle(a, b, c, v).ok()? == Ordering::Greater {
                        hole.push(n);
                    }
                }
            }
        }
        Some(most)
    }

    /// Inserts a point of a triangle: the first of `points` that does no harm. Where all of them do, nothing,
    /// or if `must` the one with the least.
    fn insert(&mut self, tri: u32, points: [Option<[f64; 2]>; 2], must: bool) -> Option<bool> {
        let mut best: Option<(f64, [f64; 2])> = None;
        for at in points.into_iter().flatten() {
            let Some(harm) = self.put(tri, at, false)? else { continue };
            if harm <= 0.0 {
                return Some(true);
            }
            if best.is_none_or(|(least, _)| harm < least) {
                best = Some((harm, at));
            }
        }
        match best {
            Some((_, at)) if must => Some(self.put(tri, at, true)? == Some(0.0)),
            _ => Some(false),
        }
    }

    /// Inserts a point near a triangle, `anyway` or if it does no harm: its harm, zero if it was inserted, and
    /// none where that is not possible.
    fn put(&mut self, tri: u32, at: [f64; 2], anyway: bool) -> Option<Option<f64>> {
        let uv = self.uv(at);
        let p = self.surf.point(uv).ok()?;
        if !p.iter().all(|c| c.is_finite()) {
            return None;
        }
        let v = u32::try_from(self.cdt.pts.len()).ok()?;
        self.cdt.pts.push(at);
        self.xyz.push(p);
        let normal = self.surface_normal(uv);
        self.normal.push(normal);
        self.cdt.vt.push(tri);
        self.cdt.last = tri;
        let harm = if anyway { 0.0 } else { self.harm(tri, v)? };
        // The insertion changes nothing before it knows that it can.
        if harm > 0.0 || self.cdt.insert(v).is_err() {
            self.cdt.pts.pop();
            self.xyz.pop();
            self.normal.pop();
            self.cdt.vt.pop();
            return Some((harm > 0.0).then_some(harm));
        }
        // All that changed is around the new point, which lies inside.
        let start = *self.cdt.vt.get(v as usize)?;
        let mut t = start;
        let mut around = Vec::new();
        loop {
            around.push(t);
            let corner = self.cdt.tri.get(t as usize)?.iter().position(|&c| c == v)?;
            t = self.cdt.nbr.get(t as usize)?[(corner + 1) % 3];
            if t == start {
                break;
            }
            if t == NONE || around.len() > self.cdt.tri.len() {
                return None;
            }
        }
        around.sort_unstable();
        self.share_probes(&around)?;
        for t in around {
            self.renew(t)?;
        }
        Some(Some(0.0))
    }
}

impl Work<'_> {
    /// Puts a point on the middle of an inner edge, whatever it does to the triangles beside it.
    fn halve(&mut self, [a, b]: [u64; 2]) -> Option<()> {
        let (a, b) = (u32::try_from(a).ok()?, u32::try_from(b).ok()?);
        let has = |x: &[u32; 3]| x.contains(&a) && x.contains(&b);
        // A point on another edge can have taken this one away already.
        let Some(tri) = self.cdt.tri.iter().position(has) else { return Some(()) };
        let tri = u32::try_from(tri).ok()?;
        let (p, q) = (*self.cdt.pts.get(a as usize)?, *self.cdt.pts.get(b as usize)?);
        self.put(tri, [0.5 * (p[0] + q[0]), 0.5 * (p[1] + q[1])], true)?;
        Some(())
    }
}

/// Whether a place lies in a counterclockwise triangle of the chart, its edges included.
fn within([a, b, c]: [[f64; 2]; 3], at: [f64; 2]) -> Option<bool> {
    let left = |p, q| orient(p, q, at).map(|o| o != Ordering::Less);
    Some(left(a, b)? && left(b, c)? && left(c, a)?)
}

/// The triangulation of a face mesh in its chart: neighbours by their common edge, and none beyond the
/// boundary.
fn triangulation(mesh: &FaceMesh, reversed: bool) -> Option<Cdt> {
    let [su, sv] = mesh.metric;
    let pts: Vec<[f64; 2]> = mesh.chart.iter().map(|uv| [uv[0] * su, uv[1] * sv]).collect();
    let mut tri = Vec::with_capacity(mesh.tris.len());
    for t in mesh.tris.iter().chain(&mesh.poles) {
        let [a, b, c] = t.map(|v| u32::try_from(v).ok().filter(|v| (*v as usize) < pts.len()));
        // Counterclockwise in the chart, whatever the sense of the face.
        tri.push(if reversed { [a?, c?, b?] } else { [a?, b?, c?] });
    }
    let mut nbr = vec![[NONE; 3]; tri.len()];
    let mut vt = vec![0; pts.len()];
    let mut open: BTreeMap<(u32, u32), (u32, usize)> = BTreeMap::new();
    for (t, x) in (0_u32..).zip(&tri) {
        for (i, &v) in x.iter().enumerate() {
            *vt.get_mut(v as usize)? = t;
            let (a, b) = (x[(i + 1) % 3], x[(i + 2) % 3]);
            // The neighbour has the same edge in the other direction.
            if let Some((n, j)) = open.remove(&(b, a)) {
                nbr.get_mut(t as usize)?[i] = n;
                nbr.get_mut(n as usize)?[j] = t;
            } else if open.insert((a, b), (t, i)).is_some() {
                return None;
            }
        }
    }
    let con = vec![[false; 3]; tri.len()];
    // The bound on the work is looked at between two points: in the middle of one it would leave a triangulation
    // that is none.
    Some(Cdt { pts, tri, nbr, con, vt, last: 0, work: 0, max_work: u64::MAX })
}

/// Refines the mesh of a face of `body` until it meets the tolerances (module docs). Where it cannot, the
/// mesh is as good as it became, and the error says how good that is.
pub fn refine_face(mesh: &mut FaceMesh, body: &Body, params: RefineParams) -> Result<RefineReport, FaceTolerance> {
    refine_until(mesh, body, params, &[], &|| false)
}

/// As [`refine_face`], with inner edges that are split before anything else, and a question that is asked before
/// every point: whether to stop. A mesh that was stopped is sound and reported as [`ToleranceCause::Limit`].
pub(super) fn refine_until(
    mesh: &mut FaceMesh,
    body: &Body,
    params: RefineParams,
    split: &[[u64; 2]],
    stop: &dyn Fn() -> bool,
) -> Result<RefineReport, FaceTolerance> {
    let (face, id) = (mesh.face_ix, mesh.face.clone());
    let fail = |cause, report| FaceTolerance { face, id: id.clone(), cause, report };
    let unknown = RefineReport { inserted: 0, achieved_chordal_m: f64::INFINITY, achieved_angular_rad: f64::INFINITY };
    if !params.are_sound() {
        return Err(fail(ToleranceCause::Params, unknown));
    }
    refine(mesh, body, params, split, stop)
        .unwrap_or(Err((ToleranceCause::Surface, unknown)))
        .map_err(|(cause, report)| fail(cause, report))
}

fn same_point(mesh: &FaceMesh, a: u64, b: u64) -> bool {
    let number = |v: u64| mesh.same.get(usize::try_from(v).ok()?);
    matches!((number(a), number(b)), (Some(a), Some(b)) if a == b)
}

type Outcome = Result<RefineReport, (ToleranceCause, RefineReport)>;

fn refine(
    mesh: &mut FaceMesh,
    body: &Body,
    params: RefineParams,
    split: &[[u64; 2]],
    stop: &dyn Fn() -> bool,
) -> Option<Outcome> {
    let f = body.face(mesh.face_ix).filter(|f| *f.id() == mesh.face)?;
    let own = Surf::of(f.surface())?;
    let turned = mesh.turned;
    let chart = match &turned {
        Some(s) => Chart { s: Surf::A(s), own: Some(own) },
        None => Chart { s: own, own: None },
    };
    let surf = chart.s;
    let reversed = f.sense() == Sense::Reversed;
    let cdt = triangulation(mesh, reversed)?;
    let places = mesh.places.clone();
    let before = cdt.pts.len();
    let mut work = Work {
        cdt,
        surf,
        metric: mesh.metric,
        normal: Vec::with_capacity(before),
        xyz: places,
        params,
        made: Vec::new(),
        count: 0,
        heap: BinaryHeap::new(),
        probes: Vec::new(),
        probes_of: Vec::new(),
    };
    for uv in &mesh.chart {
        let normal = work.surface_normal(*uv);
        work.normal.push(normal);
    }
    work.lay_probes()?;
    for edge in split {
        work.halve(*edge)?;
    }
    let tris = u32::try_from(work.cdt.tri.len()).ok()?;
    (0..tris).try_for_each(|t| work.renew(t))?;
    let mut at_limit = false;
    while let Some(task) = work.heap.pop() {
        if work.made.get(task.tri as usize) != Some(&task.made) {
            continue;
        }
        // One point adds two triangles.
        if work.cdt.tri.len() + 2 > params.max_tris_face || work.cdt.work >= params.max_work || stop() {
            at_limit = true;
            break;
        }
        let m = work.measure(task.tri)?;
        work.insert(task.tri, m.points, m.chordal_m > params.chordal_m)?;
    }
    // The end: what every triangle has now, in an order that does not depend on how it came about.
    let mut report = RefineReport { inserted: work.cdt.pts.len() - before, ..RefineReport::default() };
    let mut out = Vec::with_capacity(work.cdt.tri.len());
    let mut poles = Vec::new();
    for (t, x) in (0_u32..).zip(&work.cdt.tri) {
        let m = work.measure(t)?;
        report.achieved_chordal_m = larger(report.achieved_chordal_m, m.chordal_m);
        report.achieved_angular_rad = larger(report.achieved_angular_rad, m.angular_rad);
        let t = if reversed { [x[0], x[2], x[1]] } else { *x }.map(u64::from);
        let first = (0..3).fold(0, |best, k| if t[k] < t[best] { k } else { best });
        let t = [t[first], t[(first + 1) % 3], t[(first + 2) % 3]];
        // As in GEO.CAD.TESS.FACE: two points of the boundary that are the same shared point.
        if (0..3).any(|k| same_point(mesh, t[k], t[(k + 1) % 3])) {
            poles.push(t);
        } else {
            out.push(t);
        }
    }
    out.sort_unstable();
    poles.sort_unstable();
    let mut next = mesh.same.iter().copied().max()?;
    for (at, &xyz) in work.cdt.pts.iter().zip(&work.xyz).skip(before) {
        let uv = work.uv(*at);
        mesh.verts.push(VertexRef::Interior { uv: chart.own_uv(uv).ok()?, xyz });
        mesh.chart.push(uv);
        next = next.checked_add(1)?;
        mesh.same.push(next);
    }
    mesh.places = work.xyz;
    mesh.tris = out;
    mesh.poles = poles;
    mesh.deviation_m = report.achieved_chordal_m;
    let good = report.achieved_chordal_m <= params.chordal_m && report.achieved_angular_rad <= params.angular_rad;
    Some(match (good, at_limit) {
        (true, _) => Ok(report),
        (false, true) => Err((ToleranceCause::Limit, report)),
        (false, false) => Err((ToleranceCause::Boundary, report)),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::topo::pcurve::{derive_pcurves, DEFAULT_TOL_M};
    use crate::*;
    use core::cell::Cell;
    use core::f64::consts::FRAC_PI_2;

    /// A quarter of a cylinder of radius and height 10 mm, open.
    fn quarter() -> Body {
        let r = 0.01;
        let mut b = BodyBuilder::new(*b"refine-quarter-0");
        let frame = |z: f64| Frame { origin: [0.0, 0.0, z], axis: [0.0, 0.0, 1.0], ref_dir: [1.0, 0.0, 0.0] };
        let at = [[r, 0.0, 0.0], [0.0, r, 0.0], [0.0, r, r], [r, 0.0, r]];
        let v = at.map(|p| b.add_vertex(p, None));
        let mut arc = |z: f64, s, e| {
            let c = CurveDef::analytic(CurveParams::Circle { frame: frame(z), radius: r }).unwrap();
            b.add_edge(Some(c), s, e, [0.0, FRAC_PI_2], None)
        };
        let (low, high) = (arc(0.0, v[0], v[1]), arc(r, v[3], v[2]));
        let mut line = |p: usize, s, e| {
            let up = Frame { origin: at[p], axis: [1.0, 0.0, 0.0], ref_dir: [0.0, 0.0, 1.0] };
            let c = CurveDef::analytic(CurveParams::Line { frame: up }).unwrap();
            b.add_edge(Some(c), s, e, [0.0, r], None)
        };
        let (left, right) = (line(1, v[1], v[2]), line(0, v[0], v[3]));
        let walk = [(low, Sense::Same), (left, Sense::Same), (high, Sense::Reversed), (right, Sense::Reversed)];
        let coedges = walk.map(|(e, s)| b.add_coedge(e, s, None, None)).to_vec();
        let l = b.add_loop(coedges, true, None);
        let s = SurfaceDef::analytic(SurfaceParams::Cylinder { frame: frame(0.0), radius: r }).unwrap();
        let f = b.add_face(s, Sense::Same, vec![l], None);
        b.add_shell(vec![f], false);
        b.build().unwrap()
    }

    #[test]
    fn a_stop_is_heard_before_every_point() {
        let body = quarter();
        let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
        let et = tessellate_edges(&body, &pc, &EdgeTessParams::new(5e-8, 0.2).unwrap()).unwrap();
        let mesh = mesh_face(&body, &pc, &et, FaceIx::at(0), &FaceMeshParams::new(1e-5).unwrap()).unwrap();
        for most in [0, 1, 7] {
            let (mut mesh, asked) = (mesh.clone(), Cell::new(0));
            let stop = || asked.replace(asked.get() + 1) >= most;
            let e = refine_until(&mut mesh, &body, RefineParams::new(1e-7, 0.2), &[], &stop).unwrap_err();
            assert_eq!((e.cause, e.report.inserted, asked.get()), (ToleranceCause::Limit, most, most + 1));
        }
    }
}
