//! Where a nominal is, for a statement about the points around a place (spec node `SCAN.CMP.CPT` REQ-014,
//! REQ-020): the nearest point of it to a measured point, and where a line meets it.
use super::*;

/// The nearest point of a nominal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Nearest {
    pub foot: [f64; 3],
    /// Positive on the outside of the material, as far as the nominal has a side there.
    pub distance: f64,
    /// The outward unit normal at the foot, on an edge or a corner that of its faces together; `None` where the
    /// nominal has no side.
    pub normal: Option<[f64; 3]>,
}

fn failed(error: PointError) -> DevError {
    DevError::of_point(0, error)
}

/// The point of `nominal` nearest to `point`, within `reach` metres.
///
/// # Errors
///
/// As [`deviation`], but a search without an answer for this point is an error here too
/// ([`DevError::of_the_point`]); `scan.cmp.invalid_parameter` for a nominal that is neither a mesh nor a CAD body.
pub fn nearest(point: [f64; 3], nominal: NominalRef<'_, '_>, reach: f64) -> Result<Option<Nearest>, DevError> {
    DevParams { method: Method::Normal, max_distance: reach, max_angle: PI }.check()?;
    check_point(point, None)?;
    let (foot, distance, side) = match nominal {
        NominalRef::Mesh(t) | NominalRef::ActualMesh(t) => {
            let query = MeshQuery { max_distance: Some(reach), subset: None };
            match t.target().closest(point, &query).map_err(|e| failed(PointError::Dist(e)))? {
                MeshProjection::NoHit => return Ok(None),
                MeshProjection::Hit(hit) => (hit.foot, hit.dist, mesh_side(t, &hit).map_err(failed)?),
            }
        }
        NominalRef::Cad(c) => {
            let opts = ProjectionOptions { max_distance: Some(reach), ..ProjectionOptions::default() };
            let Some((_, hit)) = c.closest(point, &opts).map_err(|e| failed(PointError::Body(e)))? else {
                return Ok(None);
            };
            (hit.foot, hit.distance, cad_side(c, &point, &hit).map_err(failed)?.0)
        }
        _ => return Err(DevError::InvalidParameter { name: "nominal" }),
    };
    let normal = match side {
        Side::Normal(n) | Side::Border(n) => Some(n),
        Side::None => None,
    };
    let inside = normal.is_some_and(|n| dot(&sub(&point, &foot), &n) < 0.);
    Ok(Some(Nearest { foot, distance: if inside { 0. - distance } else { distance }, normal }))
}

/// Where a line meets a nominal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Crossing {
    /// At this parameter.
    At(f64),
    Nothing,
    /// The search along the line did not come to an end, or the search for the nearest point had no answer at one
    /// of its steps.
    Unknown,
}

/// How near, in metres, a point of a line is on a CAD face, and the least step along the line.
const TOUCHES: f64 = 1e-6;
/// Most steps along a line.
const WALK: usize = 256;

/// Where the line `point + t direction`, `t` from `from` to `to`, meets a face of the nominal whose outward normal
/// has at least the cosine `least` with `direction`: the crossing nearest to `point`. On a mesh it is exact. On a
/// CAD body the line is walked in steps as long as the distance to the nearest face, so that no face is
/// passed over, and the crossing is right to about a thousandth of a millimetre.
///
/// # Errors
///
/// As [`nearest`].
pub fn crossing(
    point: [f64; 3],
    direction: [f64; 3],
    nominal: NominalRef<'_, '_>,
    [from, to]: [f64; 2],
    least: f64,
) -> Result<Crossing, DevError> {
    check_point(point, Some(direction))?;
    if !(from.is_finite() && to.is_finite()) {
        return Err(DevError::InvalidParameter { name: "range" });
    }
    if from > to {
        return Ok(Crossing::Nothing);
    }
    match nominal {
        NominalRef::Mesh(t) | NominalRef::ActualMesh(t) => crossing_of_mesh(point, direction, t, [from, to], least),
        NominalRef::Cad(_) => {
            let ahead = walk(point, direction, direction, nominal, [if from > 0. { from } else { 0. }, to], least)?;
            // Nothing beyond the first crossing can be nearer.
            let bound = if let Crossing::At(t) = ahead { t } else { f64::INFINITY };
            let back = direction.map(|x| 0. - x);
            let to = if 0. - from < bound { 0. - from } else { bound };
            let behind = walk(point, back, direction, nominal, [0., to], least)?;
            Ok(match (ahead, behind) {
                (Crossing::Unknown, _) | (_, Crossing::Unknown) => Crossing::Unknown,
                (_, Crossing::At(t)) if t < bound => Crossing::At(0. - t),
                (at, _) => at,
            })
        }
        _ => Err(DevError::InvalidParameter { name: "nominal" }),
    }
}

fn crossing_of_mesh(
    point: V3,
    direction: V3,
    mesh: &SignTarget<'_>,
    [from, to]: [f64; 2],
    least: f64,
) -> Result<Crossing, DevError> {
    let inconsistent = || failed(PointError::Inconsistent);
    let target = mesh.target();
    let shear = RayShear::new(direction).ok_or_else(inconsistent)?;
    let mut best: Option<f64> = None;
    for t in target.bvh().ray(point, direction, from, to).map_err(|_| inconsistent())? {
        let tri = target.mesh().triangle(t).ok_or_else(inconsistent)?;
        let mut corners = [[0.0; 3]; 3];
        for (c, v) in corners.iter_mut().zip(tri) {
            *c = target.mesh().vertex(v).ok_or_else(inconsistent)?;
        }
        let Some(at) = shear.hit(point, corners).filter(|s| (from..=to).contains(s)) else { continue };
        if best.is_some_and(|b| b.abs() <= at.abs()) {
            continue;
        }
        let [a, b, c] = corners;
        if unit(&cross(&sub(&b, &a), &sub(&c, &a))).is_some_and(|n| dot(&n, &direction) >= least) {
            best = Some(at);
        }
    }
    Ok(best.map_or(Crossing::Nothing, Crossing::At))
}

/// The first crossing on the way from `from` to `to` along `way`, by a face that faces as `direction` does.
fn walk(
    point: V3,
    way: V3,
    direction: V3,
    nominal: NominalRef<'_, '_>,
    [from, to]: [f64; 2],
    least: f64,
) -> Result<Crossing, DevError> {
    let mut t = from;
    for _ in 0..WALK {
        if t > to {
            return Ok(Crossing::Nothing);
        }
        let q = [0, 1, 2].map(|k| point[k] + t * way[k]);
        let left = to - t + TOUCHES;
        let near = match nearest(q, nominal, left) {
            Ok(Some(near)) => near,
            Ok(None) => return Ok(Crossing::Nothing),
            // Nobody knows how far the next step may go.
            Err(e) if e.of_the_point().is_some() => return Ok(Crossing::Unknown),
            Err(e) => return Err(e),
        };
        let d = near.distance.abs();
        if d <= TOUCHES {
            if near.normal.is_some_and(|n| dot(&n, &direction) >= least) {
                return Ok(Crossing::At(t));
            }
            t += TOUCHES;
        } else {
            t += d;
        }
    }
    Ok(Crossing::Unknown)
}
