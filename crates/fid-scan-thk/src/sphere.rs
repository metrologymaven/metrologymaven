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
//! The triangles touching the start vertex are not candidates: the facets of a curved surface cut
//! into every ball at their common vertex, so with them no curved wall would have a thickness. Nor
//! are synthesized triangles, nor in a cloud the points of the start point's own side.

use crate::field::{Outcome, ThicknessFieldBuilder};
use crate::wall::{along, dot, sub, CloudSurface, Kind, MeshSurface, SurfaceView, WallParams, V3};
use crate::ThkError;
use fid_geo_dist::batch::BatchConfig;
use fid_geo_dist::mesh::closest_on_triangle;
use std::ops::ControlFlow;
use std::sync::atomic::AtomicBool;

/// Most iterations at one point.
pub const MAX_STEPS: usize = 64;

/// Measures every selected point of `surface` into `out`.
pub fn sphere_thickness(
    surface: &SurfaceView<'_>,
    params: &WallParams,
    selection: Option<&[bool]>,
    config: &BatchConfig,
    cancel: &AtomicBool,
    out: &mut ThicknessFieldBuilder,
) -> Result<(), ThkError> {
    params.check()?;
    match &surface.kind {
        Kind::Mesh(m) => surface
            .each(selection, config, cancel, out, |i, p, n| shrink(p, n, params, |c, r| nearest_on_mesh(m, i, c, r))),
        Kind::Cloud(cloud) => surface.each(selection, config, cancel, out, |_, p, n| {
            shrink(p, n, params, |c, r| nearest_in_cloud(surface, cloud, n, c, r))
        }),
    }
}

fn shrink(
    p: &V3,
    n: &V3,
    params: &WallParams,
    nearest: impl Fn(&V3, f64) -> Result<Option<V3>, ThkError>,
) -> Result<Outcome, ThkError> {
    let mut r = params.max_thickness / 2.0;
    let mut touched = false;
    for _ in 0..MAX_STEPS {
        let c = along(p, -r, n);
        let next = match nearest(&c, r)? {
            Some(q) => {
                let v = sub(p, &q);
                let depth = dot(n, &v);
                // A point not below the tangent plane cannot be inside the ball but for rounding.
                if depth > 0.0 {
                    dot(&v, &v) / (2.0 * depth)
                } else {
                    r
                }
            }
            None => r,
        };
        if next >= r {
            return Ok(if touched { Outcome::Valid(2.0 * r) } else { Outcome::NoMatch });
        }
        touched = true;
        let change = r - next;
        r = next;
        if change < params.tolerance {
            return Ok(Outcome::Valid(2.0 * r));
        }
    }
    Ok(Outcome::NoMatch)
}

/// The surface point nearest to `c` if it is closer than `r` (ties: lowest triangle).
fn nearest_on_mesh(m: &MeshSurface<'_>, start: usize, c: &V3, r: f64) -> Result<Option<V3>, ThkError> {
    let mut best: (f64, u64, Option<V3>) = (r * r, u64::MAX, None);
    let mut failed = None;
    let walk = m.bvh.ordered_visit(*c, |leaf| {
        if leaf.lower_bound_sq() > best.0 {
            return ControlFlow::Break(());
        }
        for t in leaf.triangles() {
            if m.synthesized.get(t as usize) != Some(&false) {
                continue;
            }
            let Some((q, ids)) = m.corners(t) else {
                failed = Some(ThkError::Surface("triangle index"));
                return ControlFlow::Break(());
            };
            if m.touches(&ids, start) {
                continue;
            }
            match closest_on_triangle(*c, q[0], q[1], q[2]) {
                Ok(foot) => {
                    if foot.dist2 < best.0 || (foot.dist2 == best.0 && best.2.is_some() && t < best.1) {
                        best = (foot.dist2, t, Some(foot.foot));
                    }
                }
                Err(e) => {
                    failed = Some(ThkError::Surface(e.code()));
                    return ControlFlow::Break(());
                }
            }
        }
        ControlFlow::Continue(())
    });
    walk.map_err(|e| ThkError::Surface(e.code()))?;
    match failed {
        Some(e) => Err(e),
        None => Ok(best.2),
    }
}

/// The point of the opposite side nearest to `c` if it is closer than `r` (ties: lowest index).
fn nearest_in_cloud(
    surface: &SurfaceView<'_>,
    cloud: &CloudSurface,
    n: &V3,
    c: &V3,
    r: f64,
) -> Result<Option<V3>, ThkError> {
    let near = cloud.tree.radius(&cloud.points, *c, r).map_err(|e| ThkError::Surface(e.code()))?;
    let mut best: Option<(f64, u64)> = None;
    for q in near {
        if surface.normal(q.index as usize).is_none_or(|other| dot(&other, n) > 0.0) || q.dist2 >= r * r {
            continue;
        }
        if best.is_none_or(|b| q.dist2 < b.0 || (q.dist2 == b.0 && q.index < b.1)) {
            best = Some((q.dist2, q.index));
        }
    }
    best.map(|(_, i)| cloud.points.point(i).ok_or(ThkError::Surface("point index"))).transpose()
}
