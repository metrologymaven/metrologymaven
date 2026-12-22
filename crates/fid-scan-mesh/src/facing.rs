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
    let failed = |code| MeshOpError::Op { code };
    let query = MeshQuery { max_distance: None, subset: None };
    let MeshProjection::Hit(h) = surface.closest(q, &query).map_err(|e| failed(e.code()))? else { return Ok(None) };
    let first = Nearest { tri: h.tri, foot: h.foot, dist: h.dist, feature: h.feature, facing: true };
    let Some(n) = n else { return Ok(Some(first)) };
    let long = norm(n)?;
    let mesh = surface.mesh();
    let faces = |t: u64| -> Result<bool> {
        let [a, b, c] = mesh.triangle(t).unwrap_or_default().map(|v| mesh.vertex(v).unwrap_or_default());
        let m = cross(sub(b, a), sub(c, a));
        Ok(dot(m, n) >= OTHER * norm(m)? * long)
    };
    if faces(h.tri)? {
        return Ok(Some(first));
    }
    let mut r = if h.dist > reach / 256. { h.dist } else { reach / 256. };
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
        if best.is_some() {
            return Ok(best);
        }
    }
    Ok(Some(Nearest { facing: false, ..first }))
}
