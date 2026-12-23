//! The best place for a zone that the datums leave free (the part of `GDT.ZONE.POSE` that has a
//! closed form), pure.
//!
//! A datum reference frame with free degrees of freedom lets the zone move, and the value of a
//! characteristic is then the least size over those moves. [`solve_zone`] finds it for the moves
//! that have an exact answer and refuses the others with `UNSUPPORTED{free_rotation}`; it never
//! gives a local optimum as the value. All coordinates are in the frame.
//!
//! # What has an exact answer
//!
//! - **Translations of a cylinder or a sphere.** The points are projected along the axis (a
//!   cylinder). With every direction free the answer is the smallest circle or sphere that holds
//!   the points (`fid-fit`, `fit.circle2d.mcc_welzl` and `fit.sphere.mcc_welzl`). With one free
//!   direction `u` it is the least over `t` of `max_i |q_i - t u|`. The squared distance is
//!   `t^2 - 2 a_i t + c_i`, so the greatest is `t^2` plus the upper envelope of lines, which is
//!   convex; its least is at the vertex of one parabola or where two of them cross. Every
//!   candidate is evaluated, so there is no iteration and no tolerance. A sphere with two free
//!   directions is refused (no drawing needs it: a point located by one plane).
//! - **Translations of two planes.** The least size is the spread of the points along the normal.
//! - **The rotation about the axis of the frame that a zone of two planes stands parallel to**
//!   (a face perpendicular to the primary datum and nothing else). The value is the least width
//!   of the points seen along that axis. The least width of a convex polygon is attained with one
//!   side of the slab on an edge, so the edges of the hull are the candidates.
//! - **The rotation about the axis of the frame that a zone of two planes leans to** (a face at an
//!   angle to the primary datum and nothing else). The normal goes round a cone. For any two points
//!   the height of one over the other is then one sine curve in the angle of turn, and the size is the
//!   greatest of these curves. So the least of the curves that are the greatest at the ends and in the
//!   middle of a stretch is a bound from below for the whole stretch. Stretches are halved until no one can
//!   hold a size that is less by more than [`CONE_TOL`] of the extent of the points ([`MAX_STRETCHES`]
//!   at most, else it is refused). The answer is the least over the whole turn within that.
//!
//! A rotation about an axis parallel to a cylinder adds nothing when both translations across the
//! cylinder are free, and a rotation about the axis of the cylinder itself never does anything;
//! neither is counted as a move. Any other free rotation is refused.

use super::payload::{cross, dot, finite, norm, sub, V3};
use crate::drf::build::{Dof, DofSet};
use fid_fit::vor::convex_hull;
use fid_fit::xchk::{mcc_circle2d_welzl, mcc_sphere_welzl};
use fid_num::f::sqrt;
use std::fmt;

/// Directions closer to parallel or perpendicular than this count as exactly so. The directions
/// here are nominal and exact, so this only absorbs rounding.
pub const DIRECTION_TOL: f64 = 1e-9;
/// Largest number of points that the line search over one direction takes. It looks at the hull of
/// the envelope only, and an axis has two points.
pub const MAX_LINE_POINTS: usize = 4096;
/// How far above the least size the one that is given can be, as a part of the extent of the points.
pub const CONE_TOL: f64 = 1e-12;
/// The most stretches of the turn that are looked at.
pub const MAX_STRETCHES: usize = 100_000;
/// Stretches at the start. Each is shorter than half a turn, so a curve has at most one lowest place in it.
const FIRST_STRETCHES: usize = 16;
const SEED: u64 = 0;

/// The zone to place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FreeZone {
    /// Two parallel planes with this unit normal; their size is the distance between them.
    TwoPlanes {
        /// The normal.
        normal: V3,
    },
    /// A cylinder with this unit direction, nominally through `point`; its size is a diameter.
    Cylinder {
        /// The direction.
        direction: V3,
        /// A point of the true axis.
        point: V3,
    },
    /// A sphere nominally centred at `point`; its size is a diameter.
    Sphere {
        /// The true position.
        point: V3,
    },
}

/// Where the zone ended up.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    /// The size that holds every point, in metres.
    pub size_m: f64,
    /// The point that needs it (the lowest on ties).
    pub driving_index: usize,
    /// The point furthest the other way, for two planes.
    pub opposite_index: Option<usize>,
    /// The centre of the zone.
    pub origin: V3,
    /// Its direction or normal; for a sphere `[0, 0, 0]`.
    pub direction: V3,
    /// Whether anything was free to move.
    pub optimised: bool,
}

/// Why a zone could not be placed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoseError {
    /// `UNSUPPORTED{reason}`: a free move without an exact answer.
    Unsupported {
        /// `free_rotation` or `free_translation`.
        reason: &'static str,
    },
    /// `non_unit_direction`.
    NonUnitDirection,
    /// `empty_points`.
    EmptyPoints,
    /// `nan_input`: NaN, infinite or overflowing.
    NanInput,
    /// `zone_solve_failed{code}`: a fit refused.
    SolveFailed {
        /// The code of the fit.
        code: String,
    },
}

impl PoseError {
    /// The stable code.
    pub const fn code(&self) -> &'static str {
        match self {
            PoseError::Unsupported { .. } => "UNSUPPORTED",
            PoseError::NonUnitDirection => "non_unit_direction",
            PoseError::EmptyPoints => "empty_points",
            PoseError::NanInput => "nan_input",
            PoseError::SolveFailed { .. } => "zone_solve_failed",
        }
    }
}

impl fmt::Display for PoseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PoseError::Unsupported { reason } => write!(f, "UNSUPPORTED{{{reason}}}"),
            PoseError::SolveFailed { code } => write!(f, "zone_solve_failed{{{code}}}"),
            _ => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for PoseError {}

/// A solver of the placement problem. The product uses [`ExactPose`].
pub trait ZonePose {
    /// The least size of `zone` around `points` over the moves in `free`.
    fn place(&self, zone: &FreeZone, points: &[V3], free: DofSet) -> Result<Placed, PoseError>;
}

/// [`solve_zone`] as a [`ZonePose`].
#[derive(Debug, Clone, Copy, Default)]
pub struct ExactPose;

impl ZonePose for ExactPose {
    fn place(&self, zone: &FreeZone, points: &[V3], free: DofSet) -> Result<Placed, PoseError> {
        solve_zone(zone, points, free)
    }
}

const AXES: [V3; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

fn axes_of(free: DofSet, dofs: [Dof; 3]) -> Vec<V3> {
    dofs.iter().zip(AXES).filter(|(d, _)| free.contains(**d)).map(|(_, a)| a).collect()
}

fn along(p: V3, d: V3, t: f64) -> V3 {
    [p[0] + t * d[0], p[1] + t * d[1], p[2] + t * d[2]]
}

fn unit(v: V3) -> Result<V3, PoseError> {
    let n = norm(v).map_err(|_| PoseError::NanInput)?;
    if n > 0.0 {
        Ok(v.map(|x| x / n))
    } else {
        Err(PoseError::NanInput)
    }
}

fn length(v: V3) -> Result<f64, PoseError> {
    norm(v).map_err(|_| PoseError::NanInput)
}

/// Two unit directions across `d` that make a right-handed frame with it.
fn across(d: V3) -> Result<(V3, V3), PoseError> {
    let mut k = 0;
    for i in 1..3 {
        if d[i].abs() < d[k].abs() {
            k = i;
        }
    }
    let e = unit(cross(d, AXES[k]))?;
    Ok((e, cross(d, e)))
}

/// The moves of `free` that move a zone; `None` for the directions if the rotation has no exact
/// answer.
struct Moves {
    translations: Vec<V3>,
    rotation: Option<V3>,
}

fn moves(zone: &FreeZone, free: DofSet) -> Result<Moves, PoseError> {
    let t = axes_of(free, [Dof::Tx, Dof::Ty, Dof::Tz]);
    let r = axes_of(free, [Dof::Rx, Dof::Ry, Dof::Rz]);
    let no = |reason| Err(PoseError::Unsupported { reason });
    match zone {
        FreeZone::TwoPlanes { normal } => {
            let turning: Vec<V3> = r.into_iter().filter(|a| dot(*a, *normal).abs() < 1.0 - DIRECTION_TOL).collect();
            match turning.as_slice() {
                [] => Ok(Moves { translations: t, rotation: None }),
                [one] => Ok(Moves { translations: t, rotation: Some(*one) }),
                _ => no("free_rotation"),
            }
        }
        FreeZone::Cylinder { direction, point } => {
            let mut moving = Vec::new();
            for a in &t {
                let c = dot(*a, *direction);
                let v = along(*a, *direction, -c);
                if length(v)? > DIRECTION_TOL {
                    moving.push(unit(v)?);
                }
            }
            // Two free axes can move the zone in one direction only.
            if let [first, rest @ ..] = moving.as_slice() {
                let first = *first;
                let second = rest.iter().copied().find(|v| dot(*v, first).abs() < 1.0 - DIRECTION_TOL);
                moving = [Some(first), second].into_iter().flatten().collect();
            }
            for a in r {
                if length(cross(a, *direction))? > DIRECTION_TOL {
                    return no("free_rotation");
                }
                // The axis of the rotation passes through the origin.
                let arm = length(cross(*point, a))?;
                if arm > 0.0 && moving.len() < 2 {
                    return no("free_rotation");
                }
            }
            Ok(Moves { translations: moving, rotation: None })
        }
        FreeZone::Sphere { point } => {
            for a in r {
                if length(cross(*point, a))? > 0.0 && t.len() < 3 {
                    return no("free_rotation");
                }
            }
            if t.len() == 2 {
                return no("free_translation");
            }
            Ok(Moves { translations: t, rotation: None })
        }
    }
}

/// The extremes of `n . p`: the greatest, its index, the least and its index, the lowest on ties.
pub(crate) fn spread(points: &[V3], n: V3) -> Result<(f64, usize, f64, usize), PoseError> {
    let mut out: Option<(f64, usize, f64, usize)> = None;
    for (i, p) in points.iter().enumerate() {
        let h = dot(n, *p);
        if !h.is_finite() {
            return Err(PoseError::NanInput);
        }
        let (mut hi, mut ihi, mut lo, mut ilo) = out.unwrap_or((h, i, h, i));
        if h > hi {
            (hi, ihi) = (h, i);
        }
        if h < lo {
            (lo, ilo) = (h, i);
        }
        out = Some((hi, ihi, lo, ilo));
    }
    out.ok_or(PoseError::EmptyPoints)
}

fn slab(points: &[V3], n: V3, optimised: bool) -> Result<Placed, PoseError> {
    let (hi, ihi, lo, ilo) = spread(points, n)?;
    let (Some(a), Some(b)) = (points.get(ihi), points.get(ilo)) else { return Err(PoseError::EmptyPoints) };
    let middle = [0, 1, 2].map(|k| 0.5 * (a[k] + b[k]));
    let size_m = (hi - lo) + 0.0;
    if !size_m.is_finite() {
        return Err(PoseError::NanInput);
    }
    Ok(Placed { size_m, driving_index: ihi, opposite_index: Some(ilo), origin: middle, direction: n, optimised })
}

/// The least width over the rotations about `axis`.
fn narrowest(points: &[V3], axis: V3) -> Result<Placed, PoseError> {
    let (e1, e2) = across(axis)?;
    let flat: Vec<[f64; 2]> = points.iter().map(|p| [dot(e1, *p), dot(e2, *p)]).collect();
    // Points that lie in one line have no hull; the slab then lies along that line.
    let hull = convex_hull(&flat).unwrap_or_default();
    let mut edges: Vec<([f64; 2], [f64; 2])> = Vec::new();
    for (i, a) in hull.iter().enumerate() {
        let b = hull.get((i + 1) % hull.len()).unwrap_or(a);
        if let (Some(p), Some(q)) = (flat.get(*a), flat.get(*b)) {
            edges.push((*p, *q));
        }
    }
    if edges.is_empty() {
        let first = flat.first().ok_or(PoseError::EmptyPoints)?;
        let gap = |p: &[f64; 2]| (p[0] - first[0]) * (p[0] - first[0]) + (p[1] - first[1]) * (p[1] - first[1]);
        let mut far = first;
        for p in &flat {
            if gap(p) > gap(far) {
                far = p;
            }
        }
        edges.push((*first, *far));
    }
    let mut best: Option<Placed> = None;
    for (p, q) in edges {
        let (du, dv) = (q[0] - p[0], q[1] - p[1]);
        if du == 0.0 && dv == 0.0 {
            continue;
        }
        let n = unit([0, 1, 2].map(|k| -dv * e1[k] + du * e2[k]))?;
        let placed = slab(points, n, true)?;
        if best.as_ref().is_none_or(|b| placed.size_m < b.size_m) {
            best = Some(placed);
        }
    }
    match best {
        Some(b) => Ok(b),
        None => slab(points, e1, true),
    }
}

/// The height of one point over another while the normal goes round its cone: `rise + a cos t + b sin t`.
#[derive(Debug, Clone, Copy)]
struct Curve {
    rise: f64,
    a: f64,
    b: f64,
}

/// An angle of turn with its cosine and sine.
type Turn = (f64, f64, f64);

impl Curve {
    fn at(&self, (_, c, s): Turn) -> f64 {
        self.rise + self.a * c + self.b * s
    }

    /// The least value between two turns that are less than half a turn apart.
    fn least(&self, from: Turn, to: Turn) -> Result<f64, PoseError> {
        let slope = |(_, c, s): Turn| self.b * c - self.a * s;
        if slope(from) < 0.0 && slope(to) > 0.0 {
            return Ok(self.rise - sqrt(self.a * self.a + self.b * self.b).map_err(|_| PoseError::NanInput)?);
        }
        Ok(self.at(from).min(self.at(to)))
    }
}

/// The least width over the rotations about `axis` of two planes that lean to it.
fn leaning(points: &[V3], axis: V3, normal: V3) -> Result<Placed, PoseError> {
    let along_axis = dot(axis, normal);
    let aside = along(normal, axis, -along_axis);
    let lean = length(aside)?;
    let e1 = unit(aside)?;
    let e2 = cross(axis, e1);
    let first = points.first().ok_or(PoseError::EmptyPoints)?;
    // About one of the points, so that a place far from the origin costs no digits.
    let near: Vec<V3> = points.iter().map(|p| sub(*p, *first)).collect();
    let mut extent = 0.0f64;
    for p in &near {
        extent = extent.max(length(*p)?);
    }
    let turn = |t: f64| -> Result<Turn, PoseError> {
        let bad = |_| PoseError::NanInput;
        Ok((t, fid_num::f::cos(t).map_err(bad)?, fid_num::f::sin(t).map_err(bad)?))
    };
    let facing = |(_, c, s): Turn| [0, 1, 2].map(|k| along_axis * axis[k] + lean * (c * e1[k] + s * e2[k]));
    // The size at a turn, and the curve of the two points that make it.
    let look = |t: Turn| -> Result<(f64, Curve), PoseError> {
        let (hi, i, lo, j) = spread(&near, facing(t))?;
        let (Some(p), Some(q)) = (near.get(i), near.get(j)) else { return Err(PoseError::EmptyPoints) };
        let d = sub(*p, *q);
        let curve = Curve { rise: along_axis * dot(axis, d), a: lean * dot(e1, d), b: lean * dot(e2, d) };
        Ok((hi - lo, curve))
    };
    let step = 2.0 * std::f64::consts::PI / FIRST_STRETCHES as f64;
    let mut ends = Vec::with_capacity(FIRST_STRETCHES + 1);
    for k in 0..=FIRST_STRETCHES {
        let t = turn(k as f64 * step)?;
        ends.push((t, look(t)?));
    }
    let mut best = (f64::INFINITY, ends.first().ok_or(PoseError::EmptyPoints)?.0);
    let mut take = |t: Turn, size: f64| {
        if size < best.0 {
            best = (size, t);
        }
        best
    };
    for (t, (size, _)) in &ends {
        take(*t, *size);
    }
    let mut open: Vec<_> = ends.iter().copied().zip(ends.iter().copied().skip(1)).collect();
    let mut looked = 0;
    while let Some((from, to)) = open.pop() {
        looked += 1;
        if looked > MAX_STRETCHES {
            return Err(PoseError::Unsupported { reason: "free_rotation" });
        }
        let middle = turn(0.5 * (from.0 .0 + to.0 .0))?;
        let seen = look(middle)?;
        let best = take(middle, seen.0);
        let mut below = f64::NEG_INFINITY;
        for curve in [from.1 .1, seen.1, to.1 .1] {
            below = below.max(curve.least(from.0, to.0)?);
        }
        if below < best.0 - CONE_TOL * extent {
            open.push((from, (middle, seen)));
            open.push(((middle, seen), to));
        }
    }
    let best = take(turn(0.0)?, f64::INFINITY);
    slab(points, unit(facing(best.1))?, true)
}

/// The furthest point from `centre` in the space across `direction` (all of space without one).
fn furthest(points: &[V3], centre: V3, direction: Option<V3>) -> Result<(f64, usize), PoseError> {
    let mut best: Option<(f64, usize)> = None;
    for (i, p) in points.iter().enumerate() {
        let r = sub(*p, centre);
        let q = direction.map_or(r, |d| along(r, d, -dot(d, r)));
        let w = length(q)?;
        if best.is_none_or(|(b, _)| w > b) {
            best = Some((w, i));
        }
    }
    best.ok_or(PoseError::EmptyPoints)
}

/// The `t` with the least `max_i |q_i - t u|`, for `(a, c) = (q . u, q . q)`.
fn best_shift(rows: &[(f64, f64)]) -> Result<f64, PoseError> {
    if rows.len() > MAX_LINE_POINTS {
        return Err(PoseError::Unsupported { reason: "free_translation" });
    }
    let height = |t: f64| {
        let mut m = f64::NEG_INFINITY;
        for (a, c) in rows {
            let h = (t * t - 2.0 * a * t) + c;
            if h > m {
                m = h;
            }
        }
        m
    };
    let mut best: Option<(f64, f64)> = None;
    let mut look = |t: f64| {
        if t.is_finite() {
            let h = height(t);
            if h.is_finite() && best.is_none_or(|(b, _)| h < b) {
                best = Some((h, t));
            }
        }
    };
    for (i, (a, c)) in rows.iter().enumerate() {
        look(*a);
        for (b, d) in rows.iter().skip(i + 1) {
            if a != b {
                look((c - d) / (2.0 * (a - b)));
            }
        }
    }
    best.map(|(_, t)| t).ok_or(PoseError::NanInput)
}

fn round(points: &[V3], centre: V3, direction: Option<V3>, translations: &[V3]) -> Result<Placed, PoseError> {
    let failed = |e: fid_fit::contract::FitError| PoseError::SolveFailed { code: e.code().to_owned() };
    let flat = |v: V3| direction.map_or(v, |d| along(v, d, -dot(d, v)));
    let moved = match (translations, direction) {
        ([], _) => centre,
        ([u], _) => {
            let rows: Vec<(f64, f64)> = points
                .iter()
                .map(|p| {
                    let q = flat(sub(*p, centre));
                    (dot(q, *u), dot(q, q))
                })
                .collect();
            along(centre, *u, best_shift(&rows)?)
        }
        (_, Some(d)) => {
            // Coordinates from the true position, so that small distances keep their digits.
            let (e1, e2) = across(d)?;
            let plane: Vec<[f64; 2]> = points
                .iter()
                .map(|p| {
                    let q = sub(*p, centre);
                    [dot(e1, q), dot(e2, q)]
                })
                .collect();
            let c = match plane.as_slice() {
                [one] => *one,
                [a, b] => [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])],
                _ => {
                    let c = mcc_circle2d_welzl(&plane, SEED).map_err(failed)?.centre;
                    [c[0], c[1]]
                }
            };
            along(along(centre, e1, c[0]), e2, c[1])
        }
        (_, None) => match points {
            [one] => *one,
            [a, b] => [0, 1, 2].map(|k| 0.5 * (a[k] + b[k])),
            _ => mcc_sphere_welzl(points, SEED).map_err(failed)?.centre,
        },
    };
    let (radius, driving_index) = furthest(points, moved, direction)?;
    let size_m = 2.0 * radius;
    if !size_m.is_finite() {
        return Err(PoseError::NanInput);
    }
    Ok(Placed {
        size_m,
        driving_index,
        opposite_index: None,
        origin: moved,
        direction: direction.unwrap_or([0.0; 3]),
        optimised: !translations.is_empty(),
    })
}

/// The least size of `zone` that holds `points`, over the moves in `free` (module docs).
pub fn solve_zone(zone: &FreeZone, points: &[V3], free: DofSet) -> Result<Placed, PoseError> {
    if points.is_empty() {
        return Err(PoseError::EmptyPoints);
    }
    let (direction, point) = match zone {
        FreeZone::TwoPlanes { normal } => (Some(*normal), [0.0; 3]),
        FreeZone::Cylinder { direction, point } => (Some(*direction), *point),
        FreeZone::Sphere { point } => (None, *point),
    };
    if !points.iter().all(|p| finite(*p)) || !finite(point) || !direction.is_none_or(finite) {
        return Err(PoseError::NanInput);
    }
    if let Some(d) = direction {
        if (length(d)? - 1.0).abs() > super::payload::BASIS_TOL {
            return Err(PoseError::NonUnitDirection);
        }
    }
    let moves = moves(zone, free)?;
    match zone {
        FreeZone::TwoPlanes { normal } => match moves.rotation {
            Some(axis) if dot(axis, *normal).abs() <= DIRECTION_TOL => narrowest(points, axis),
            Some(axis) => leaning(points, axis, *normal),
            None => slab(points, *normal, false),
        },
        _ => round(points, point, direction, &moves.translations),
    }
}
