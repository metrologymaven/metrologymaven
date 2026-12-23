//! Inscribed-sphere wall thickness, definition `thk.sphere.v1` (spec node `SCAN.THK.SPHERE`).
//!
//! The ball touching the surface at `p` from inside the material has its centre at `c = p - r n`. The
//! thickness is the diameter of the largest one with no other surface point inside. It is found by
//! the shrinking-ball iteration: from `r` = half the maximum thickness, take the surface point `q`
//! nearest to `c`; if it is inside the ball, go on with the ball through `p` and `q`, whose radius is
//! `|p - q|^2 / (2 n . (p - q))`. The radii only fall, so the first empty ball is the largest one.
//!
//! The iteration stops when the radius changes by less than the tolerance. After [`MAX_STEPS`] steps
//! without that the point is `NO_MATCH`. A first ball that is already empty means that the thickness
//! is not known to be within the maximum, which is `NO_MATCH` too.
//!
//! The triangles within epsilon of the start point are its own faces and not candidates: the facets of
//! a curved surface cut into every ball at their common vertex, so with them no curved wall would have
//! a thickness. Nor are synthesized triangles, nor in a cloud the points of the start point's own side, whose
//! normal is less than a right angle less [`OWN_FACE_ANGLE`] from the start normal.
//!
//! # Where no ball fits
//!
//! On a sharp edge or corner no ball touches the surface from inside, but with the own faces left out
//! the iteration still ends, at a ball as small as the mesh is fine. Such a ball measures the mesh, not
//! a wall, so the point is `NO_MATCH` in two cases:
//!
//! * an own face turned by more than [`OWN_FACE_ANGLE`] from the start point's tangent plane cuts into
//!   the last ball;
//! * the last ball rests on a side wall, and its radius is not above the local pitch: the longest edge at
//!   the start point, or in a cloud the distance to its sixth neighbour.
//!
//! The ball rests on a side wall when the direction from its centre to the contact is less than a right
//! angle plus [`OWN_FACE_ANGLE`] from the start normal. On a smooth surface that direction is the outward
//! normal there. On an edge that points into the material, such as the tip of a notch, it needs no choice
//! between the faces that meet, and a tip opposite the start point is a wall.
//!
//! A larger ball that rests on a side wall is the largest one there is, and is reported: next to an edge
//! the thickness falls to zero by this definition. The point is marked `edge_limited` (D-095), so that
//! no statistic takes it for a wall.

use crate::field::{Outcome, ThicknessFieldBuilder};
use crate::wall::{along, dot, sub, unit, Cancel, CloudSurface, Kind, MeshSurface, SurfaceView, WallParams, V3};
use crate::ThkError;
use fid_geo_dist::batch::BatchConfig;
use fid_geo_dist::mesh::closest_on_triangle;
use std::ops::ControlFlow;

/// Most iterations at one point.
pub const MAX_STEPS: usize = 64;
/// How far a face may turn from the tangent plane and still belong to a smooth surface, radians.
pub const OWN_FACE_ANGLE: f64 = 0.35;
/// Its cosine and sine.
const OWN_FACE_COS: f64 = 0.939_372_712_847_378_9;
const SIDE_COS: f64 = 0.342_897_807_455_451_34;

/// Measures every selected point of `surface` into `out`.
pub fn sphere_thickness(
    surface: &SurfaceView<'_>,
    params: &WallParams,
    selection: Option<&[bool]>,
    config: &BatchConfig,
    cancel: Cancel<'_>,
    out: &mut ThicknessFieldBuilder,
) -> Result<(), ThkError> {
    params.check()?;
    match &surface.kind {
        Kind::Mesh(m) => surface.each(selection, config, cancel, out, |i, p, n| {
            let last = shrink(p, n, params, |c, r| nearest_on_mesh(m, i, p, params.epsilon, c, r))?;
            let Some((r, contact)) = last else { return Ok(Outcome::NoMatch) };
            let own = own_faces(m, i, p, params.epsilon, &along(p, -r, n))?;
            let cut = own.nearest < r * OWN_FACE_COS;
            Ok(verdict(p, r, &contact, n, cut, own.pitch))
        }),
        Kind::Cloud(cloud) => surface.each(selection, config, cancel, out, |i, p, n| {
            let last = shrink(p, n, params, |c, r| nearest_in_cloud(surface, cloud, p, n, params.epsilon, c, r))?;
            let Some((r, contact)) = last else { return Ok(Outcome::NoMatch) };
            Ok(verdict(p, r, &contact, n, false, cloud_pitch(cloud, i, p)?))
        }),
    }
}

/// The largest empty ball: its radius and what it rests on. `None` is `NO_MATCH`.
type Last = Option<(f64, Contact)>;

/// A surface point.
type Contact = V3;

fn verdict(p: &V3, r: f64, contact: &Contact, n: &V3, cut: bool, pitch: f64) -> Outcome {
    let side = unit(&sub(contact, &along(p, -r, n))).is_none_or(|m| dot(&m, n) > 0.0 - SIDE_COS);
    if cut || (side && r <= pitch) {
        Outcome::NoMatch
    } else if side {
        Outcome::EdgeLimited(2.0 * r)
    } else {
        Outcome::Valid(2.0 * r)
    }
}

fn shrink(
    p: &V3,
    n: &V3,
    params: &WallParams,
    nearest: impl Fn(&V3, f64) -> Result<Option<Contact>, ThkError>,
) -> Result<Last, ThkError> {
    let mut r = params.max_thickness / 2.0;
    let mut touched = None;
    for _ in 0..MAX_STEPS {
        let c = along(p, -r, n);
        let mut next = r;
        if let Some(q) = nearest(&c, r)? {
            let v = sub(p, &q);
            let depth = dot(n, &v);
            // A point not below the tangent plane cannot be inside the ball but for rounding.
            if depth > 0.0 && dot(&v, &v) / (2.0 * depth) < r {
                next = dot(&v, &v) / (2.0 * depth);
                touched = Some(q);
            }
        }
        if r - next < params.tolerance {
            return Ok(touched.map(|q| (next, q)));
        }
        r = next;
    }
    Ok(None)
}

/// Whether `p` is within `epsilon` of a triangle.
fn at_start(p: &V3, q: &[V3; 3], epsilon: f64) -> Result<bool, ThkError> {
    let foot = closest_on_triangle(*p, q[0], q[1], q[2]).map_err(|e| ThkError::Surface(e.code()))?;
    Ok(foot.dist2 <= epsilon * epsilon)
}

/// The surface point nearest to `c` if it is closer than `r` (ties: lowest triangle), leaving out the
/// own faces of the start point `p` and synthesized triangles.
fn nearest_on_mesh(
    m: &MeshSurface<'_>,
    start: usize,
    p: &V3,
    epsilon: f64,
    c: &V3,
    r: f64,
) -> Result<Option<Contact>, ThkError> {
    let mut best: (f64, u64, Option<Contact>) = (r * r, u64::MAX, None);
    each_near(m, c, |t, q, ids, foot, reach| {
        *reach = best.0;
        let better = foot.0 < best.0 || (foot.0 == best.0 && best.2.is_some() && t < best.1);
        if better
            && m.synthesized.get(t as usize) == Some(&false)
            && !m.touches(ids, start)
            && !at_start(p, q, epsilon)?
        {
            best = (foot.0, t, Some(foot.1));
            *reach = best.0;
        }
        Ok(())
    })?;
    Ok(best.2)
}

/// The faces of the start point.
struct Own {
    /// Distance of the ball centre from them in metres.
    nearest: f64,
    /// The longest edge that meets the start point.
    pitch: f64,
}

fn own_faces(m: &MeshSurface<'_>, start: usize, p: &V3, epsilon: f64, c: &V3) -> Result<Own, ThkError> {
    let mut own = Own { nearest: f64::INFINITY, pitch: 0.0 };
    // Everything within epsilon of the start point, seen from there.
    let norm = |v: &V3| fid_num::red::norm2(v).map_err(|_| ThkError::Surface("length"));
    each_near(m, p, |t, q, ids, foot, reach| {
        *reach = epsilon * epsilon;
        if m.synthesized.get(t as usize) != Some(&false) || (foot.0 > epsilon * epsilon && !m.touches(ids, start)) {
            return Ok(());
        }
        let at = closest_on_triangle(*c, q[0], q[1], q[2]).map_err(|e| ThkError::Surface(e.code()))?;
        let d = fid_num::f::sqrt(at.dist2).map_err(|_| ThkError::Surface("length"))?;
        if d < own.nearest {
            own.nearest = d;
        }
        for corner in q {
            let e = norm(&sub(corner, p))?;
            if e > own.pitch {
                own.pitch = e;
            }
        }
        Ok(())
    })?;
    Ok(own)
}

/// Visits the triangles by their distance from `c`: number, corners, vertex numbers, squared distance
/// and foot. The visitor sets the squared distance beyond which it needs no more.
fn each_near(
    m: &MeshSurface<'_>,
    c: &V3,
    mut visit: impl FnMut(u64, &[V3; 3], &[u64; 3], (f64, V3), &mut f64) -> Result<(), ThkError>,
) -> Result<(), ThkError> {
    let mut failed = None;
    let mut reach = f64::INFINITY;
    let walk = m.bvh.ordered_visit(*c, |leaf| {
        if leaf.lower_bound_sq() > reach {
            return ControlFlow::Break(());
        }
        for t in leaf.triangles() {
            let step = m.corners(t).ok_or(ThkError::Surface("triangle index")).and_then(|(q, ids)| {
                let foot = closest_on_triangle(*c, q[0], q[1], q[2]).map_err(|e| ThkError::Surface(e.code()))?;
                visit(t, &q, &ids, (foot.dist2, foot.foot), &mut reach)
            });
            if let Err(e) = step {
                failed = Some(e);
                return ControlFlow::Break(());
            }
        }
        ControlFlow::Continue(())
    });
    walk.map_err(|e| ThkError::Surface(e.code()))?;
    failed.map_or(Ok(()), Err)
}

/// The distance of the sixth nearest other point, or of the last if there are fewer.
fn cloud_pitch(cloud: &CloudSurface, start: usize, p: &V3) -> Result<f64, ThkError> {
    let near = cloud.tree.knn(&cloud.points, *p, 7).map_err(|e| ThkError::Surface(e.code()))?;
    let last = near.iter().rev().find(|q| q.index != start as u64).map_or(0.0, |q| q.dist2);
    fid_num::f::sqrt(last).map_err(|_| ThkError::Surface("length"))
}

/// The point of the opposite side nearest to `c` if it is closer than `r` and further than `epsilon`
/// from the start point `p` (ties: lowest index).
fn nearest_in_cloud(
    surface: &SurfaceView<'_>,
    cloud: &CloudSurface,
    p: &V3,
    n: &V3,
    epsilon: f64,
    c: &V3,
    r: f64,
) -> Result<Option<Contact>, ThkError> {
    let near = cloud.tree.radius(&cloud.points, *c, r).map_err(|e| ThkError::Surface(e.code()))?;
    let mut best: Option<(f64, u64, Contact)> = None;
    for q in near {
        // A side wall is about square to the start point and stays, however it is turned.
        if surface.normal(q.index as usize).is_none_or(|other| dot(&other, n) > SIDE_COS) || q.dist2 >= r * r {
            continue;
        }
        if best.as_ref().is_none_or(|b| q.dist2 < b.0 || (q.dist2 == b.0 && q.index < b.1)) {
            let point = cloud.points.point(q.index).ok_or(ThkError::Surface("point index"))?;
            let v = sub(&point, p);
            if dot(&v, &v) > epsilon * epsilon {
                best = Some((q.dist2, q.index, point));
            }
        }
    }
    Ok(best.map(|b| b.2))
}
