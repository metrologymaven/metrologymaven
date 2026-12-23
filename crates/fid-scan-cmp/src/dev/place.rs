//! Where a nominal is, for a statement about the points around a place (spec node `SCAN.CMP.CPT` REQ-014,
//! REQ-020): the nearest point of it to a measured point, and where a line meets it.
use super::*;
use fid_geo_cad::{FaceIx, SurfaceDef};
use fid_geo_dist::TriangleSubset;
use fid_geo_nurbs::AnalyticSurface;

/// The nearest point of a nominal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Nearest {
    pub foot: [f64; 3],
    /// Positive on the outside of the material, as far as the nominal has a side there.
    pub distance: f64,
    /// The outward unit normal at the foot, on an edge or a corner that of its faces together; `None` where the
    /// nominal has no side, and ahead of a knife edge, which has a side but no direction.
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
    match nominal {
        NominalRef::Mesh(t) | NominalRef::ActualMesh(t) => {
            check(point, reach)?;
            let query = MeshQuery { max_distance: Some(reach), subset: None };
            match t.target().closest(point, &query).map_err(|e| failed(PointError::Dist(e)))? {
                MeshProjection::NoHit => Ok(None),
                MeshProjection::Hit(hit) => {
                    Ok(Some(signed_at(point, hit.foot, hit.dist, mesh_side(t, &hit).map_err(failed)?)))
                }
            }
        }
        NominalRef::Cad(c) => Ok(nearest_of(point, c, reach, None)?.map(|n| n.1)),
        _ => Err(DevError::InvalidParameter { name: "nominal" }),
    }
}

fn check(point: V3, reach: f64) -> Result<(), DevError> {
    DevParams { method: Method::Normal, max_distance: reach, max_angle: PI }.check()?;
    check_point(point, None)
}

fn signed_at(point: V3, foot: V3, distance: f64, side: Side) -> Nearest {
    let (inside, normal) = match side {
        Side::Normal(n) | Side::Border(n) => (dot(&sub(&point, &foot), &n) < 0., Some(n)),
        Side::Known { outside, .. } => (!outside, None),
        Side::None => (false, None),
    };
    Nearest { foot, distance: if inside { 0. - distance } else { distance }, normal }
}

/// [`nearest`] on some faces of a CAD body, all without `among`, and the face it lies on.
fn nearest_of(
    point: V3,
    body: &FaceSetTarget<'_>,
    reach: f64,
    among: Option<&[u64]>,
) -> Result<Option<(FaceIx, Nearest)>, DevError> {
    check(point, reach)?;
    let subset = among
        .map(|ids| TriangleSubset::new(ids, body.body().faces().len() as u64))
        .transpose()
        .map_err(|e| failed(PointError::Dist(e)))?;
    let opts = ProjectionOptions { max_distance: Some(reach), subset: subset.as_ref(), ..ProjectionOptions::default() };
    let Some((face, hit)) = body.closest(point, &opts).map_err(|e| failed(PointError::Body(e)))? else {
        return Ok(None);
    };
    let side = cad_side(body, &point, &hit).map_err(failed)?.0;
    Ok(Some((face, signed_at(point, hit.foot, hit.distance, side))))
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
/// passed over, walls beside it left out, and the crossing is right to about a thousandth of a millimetre.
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
        NominalRef::Cad(body) => {
            let ahead = walk(point, direction, direction, body, [if from > 0. { from } else { 0. }, to], least)?;
            // Nothing beyond the first crossing can be nearer.
            let bound = if let Crossing::At(t) = ahead { t } else { f64::INFINITY };
            let back = direction.map(|x| 0. - x);
            let to = if 0. - from < bound { 0. - from } else { bound };
            let behind = walk(point, back, direction, body, [0., to], least)?;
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

/// Whether no normal of a face, on whichever side, has the cosine `least` with `direction`: a wall that the line
/// can run along for ever without the crossing that is looked for. False where nobody knows.
fn is_wall(surface: &SurfaceDef, direction: V3, least: f64) -> bool {
    let Some(surface) = surface.as_analytic() else { return false };
    let along = |axis: V3| {
        let c = dot(&axis, &direction).abs();
        (c, fid_num::f::sqrt(1. - c * c).unwrap_or(0.))
    };
    let most = match surface {
        AnalyticSurface::Plane(p) => along(p.placement().axis()).0,
        AnalyticSurface::Cylinder(c) => along(c.placement().axis()).1,
        AnalyticSurface::Cone(k) => {
            let (Ok(sin), Ok(cos)) = (fid_num::f::sin(k.half_angle()), fid_num::f::cos(k.half_angle())) else {
                return false;
            };
            let (c, s) = along(k.placement().axis());
            cos * s + sin.abs() * c
        }
        AnalyticSurface::Sphere(_) | AnalyticSurface::Torus(_) => return false,
    };
    most < least - 1e-9
}

/// The faces of a body that are no walls for this line, ascending.
fn no_walls(body: &FaceSetTarget<'_>, direction: V3, least: f64) -> Vec<u64> {
    let all = (0u64..).zip(body.body().faces());
    all.filter(|(_, f)| !is_wall(f.surface(), direction, least)).map(|(i, _)| i).collect()
}

/// The first crossing on the way from `from` to `to` along `way`, by a face that faces as `direction` does.
///
/// Beside a wall the steps would be as short as the way to it. So the walls are left out as soon as one of them is
/// in the way of a step: none of them can be the crossing.
fn walk(
    point: V3,
    way: V3,
    direction: V3,
    body: &FaceSetTarget<'_>,
    [from, to]: [f64; 2],
    least: f64,
) -> Result<Crossing, DevError> {
    let mut t = from;
    let mut among: Option<Vec<u64>> = None;
    for _ in 0..WALK {
        if t > to {
            return Ok(Crossing::Nothing);
        }
        let q = [0, 1, 2].map(|k| point[k] + t * way[k]);
        let left = to - t + TOUCHES;
        let near = match nearest_of(q, body, left, among.as_deref()) {
            Ok(Some((face, near))) => {
                let wall =
                    || body.body().faces().get(face.index()).is_some_and(|f| is_wall(f.surface(), direction, least));
                if among.is_none() && wall() {
                    among = Some(no_walls(body, direction, least));
                    continue;
                }
                near
            }
            Ok(None) => return Ok(Crossing::Nothing),
            // Perhaps it is a wall that has no answer.
            Err(e) if e.of_the_point().is_some() && among.is_none() => {
                among = Some(no_walls(body, direction, least));
                continue;
            }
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
