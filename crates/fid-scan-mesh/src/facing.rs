//! The nearest triangle that faces as a place does. In a thin wall the nearest one can be that of the
//! other side, and a distance to it says nothing about how far the place moved.
use crate::edit::{cross, dot, norm, sub, Result, V};
use crate::MeshOpError;
use fid_geo_dist::mesh::closest_on_triangle;
use fid_geo_dist::{Feature, MeshProjection, MeshQuery, MeshTarget};
use fid_geo_index::PrimitiveBvh;

/// The largest cosine between a place and a triangle on the other side: they face more than 120 degrees
/// apart. Over an edge between two faces the triangle of the other face may be the nearest.
const OTHER: f64 = -0.5;

/// The closest point on a triangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Nearest {
    pub tri: u64,
    pub foot: V,
    pub dist: f64,
    pub feature: Feature,
    /// Whether the triangle faces as the place does.
    pub facing: bool,
}

/// The triangle nearest to `q` among those that do not face away from `n`, a direction of any length. If
/// there is none within `reach`, the nearest of all, which is then marked. `bvh` holds the triangles of
/// `surface` under their own numbers. `None` for a surface without triangles.
///
/// # Errors
///
/// What the projection refuses.
pub fn nearest_facing(
    surface: &MeshTarget<'_>,
    bvh: &PrimitiveBvh,
    q: V,
    n: Option<V>,
    reach: f64,
) -> Result<Option<Nearest>> {
    let Some(first) = nearest(surface, q)? else { return Ok(None) };
    let Some(n) = n else { return Ok(Some(first)) };
    facing_from(first, surface, bvh, q, n, reach).map(Some)
}

/// The triangle nearest to `q`, whichever way it faces. `None` for a surface without triangles.
///
/// # Errors
///
/// What the projection refuses.
pub fn nearest(surface: &MeshTarget<'_>, q: V) -> Result<Option<Nearest>> {
    let query = MeshQuery { max_distance: None, subset: None };
    let hit = surface.closest(q, &query).map_err(|e| MeshOpError::Op { code: e.code() })?;
    let MeshProjection::Hit(h) = hit else { return Ok(None) };
    Ok(Some(Nearest { tri: h.tri, foot: h.foot, dist: h.dist, feature: h.feature, facing: true }))
}

/// [`nearest_facing`] when the nearest triangle of all, `first`, is known.
///
/// # Errors
///
/// What the projection refuses.
pub fn facing_from(
    first: Nearest,
    surface: &MeshTarget<'_>,
    bvh: &PrimitiveBvh,
    q: V,
    n: V,
    reach: f64,
) -> Result<Nearest> {
    let failed = |code| MeshOpError::Op { code };
    let long = norm(n)?;
    let mesh = surface.mesh();
    let faces = |t: u64| -> Result<bool> {
        let [a, b, c] = mesh.triangle(t).unwrap_or_default().map(|v| mesh.vertex(v).unwrap_or_default());
        let m = cross(sub(b, a), sub(c, a));
        Ok(dot(m, n) >= OTHER * norm(m)? * long)
    };
    if faces(first.tri)? {
        return Ok(first);
    }
    let mut r = if first.dist > reach / 256. { first.dist } else { reach / 256. };
    while r <= reach {
        r *= 2.;
        let mut best: Option<Nearest> = None;
        for t in bvh.sphere(q, r).map_err(|e| failed(e.code()))? {
            if !faces(t)? {
                continue;
            }
            let [a, b, c] = mesh.triangle(t).unwrap_or_default().map(|v| mesh.vertex(v).unwrap_or_default());
            let f = closest_on_triangle(q, a, b, c).map_err(|e| failed(e.code()))?;
            let dist = norm(sub(q, f.foot))?;
            if dist <= r && best.is_none_or(|b| dist < b.dist) {
                best = Some(Nearest { tri: t, foot: f.foot, dist, feature: f.feature, facing: true });
            }
        }
        if let Some(best) = best {
            return Ok(best);
        }
    }
    Ok(Nearest { facing: false, ..first })
}
