//! How far earlier steps displaced the measured surface at a place (spec node `SCAN.CMP.CPT`,
//! REQ-009).
use super::*;
use fid_geo_dist::mesh::closest_on_triangle;
use fid_geo_dist::{MeshProjection, MeshQuery, MeshTarget};
use fid_geo_index::PrimitiveBvh;
use fid_scan_mesh::Shift;

type V3 = [f64; 3];
/// The least cosine between a direction and a surface whose displacement along it can be bounded.
const ACROSS: f64 = 0.1;

/// The displacement at a place in metres.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Displacement {
    pub metres: f64,
    /// Whether it is that of the whole mesh, because the place cannot be followed.
    pub whole_mesh: bool,
}

/// Triangles of one step whose reach is at most `reach`.
struct Class {
    reach: f64,
    bvh: PrimitiveBvh,
}

fn corners(mesh: &fid_geo_types::Mesh, t: u64) -> Option<[V3; 3]> {
    let [a, b, c] = mesh.triangle(t)?;
    Some([mesh.vertex(a)?, mesh.vertex(b)?, mesh.vertex(c)?])
}

/// The triangles of a step in classes of reach, each within a factor of two, so that few triangles that
/// count far away do not make every search a long one.
fn classes(mesh: &fid_geo_types::Mesh, shift: &Shift) -> Result<Vec<Class>> {
    let mut lists: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for t in 0..mesh.triangle_count() {
        let (amount, reach) = shift.at(t);
        if amount > 0. {
            // The exponent of the reach.
            lists.entry(reach.to_bits() >> 52).or_default().push(t);
        }
    }
    let failed = |e: fid_geo_index::BvhError| Error::new(e.code());
    let class = |list: Vec<u64>| {
        let mut reach = 0.;
        for t in &list {
            let r = shift.at(*t).1;
            reach = if r > reach { r } else { reach };
        }
        let shape = |t: &u64| corners(mesh, *t).ok_or_else(bad);
        let triangles = list.iter().map(shape).collect::<Result<Vec<_>>>()?;
        Ok(Class { reach, bvh: PrimitiveBvh::build_triangles(mesh.frame(), &triangles, &list, 1).map_err(failed)? })
    };
    lists.into_values().map(class).collect()
}

impl Project {
    /// How much the displacement of the surface of the mesh `actual` can have changed a value taken at
    /// `places` on it, each with the direction of the value, in its own frame.
    ///
    /// It is the sum over the steps of the largest displacement among the triangle there, those that
    /// share a corner with it and those whose reach contains it, divided by the least cosine between
    /// the direction and the normals of all these: a surface with slope `s` that moves by `d` moves by up to
    /// `d sqrt(1 + s^2)` along the direction. Where a normal is nearly across it, the value can be
    /// anything and the result is infinite. For a cloud it is what [`Project::trace`] says of the whole.
    pub fn displaced_at(&self, actual: Uuid, places: &[(V3, V3)]) -> Result<Vec<Displacement>> {
        let whole = self.trace(actual).displacement;
        let all = Displacement { metres: whole, whole_mesh: whole > 0. };
        if whole == 0. || !matches!(self.elements.get(&actual), Some(Element::Mesh(_) | Element::DerivedMesh(_))) {
            return Ok(vec![all; places.len()]);
        }
        let view = self.mesh(actual)?;
        let (mesh, shifts) = (view.mesh(), view.shifts());
        if shifts.is_empty() {
            return Ok(vec![all; places.len()]);
        }
        let failed = |e: fid_geo_index::BvhError| Error::new(e.code());
        let ids: Vec<u64> = (0..mesh.triangle_count()).collect();
        let bvh = PrimitiveBvh::build(mesh, &ids, 1).map_err(failed)?;
        let target = MeshTarget::new(mesh, &bvh).map_err(|e| Error::new(e.code()))?;
        let steps = shifts.iter().map(|s| classes(mesh, s)).collect::<Result<Vec<_>>>()?;
        let mut out = Vec::with_capacity(places.len());
        for &(p, direction) in places {
            let query = MeshQuery { max_distance: None, subset: None };
            let MeshProjection::Hit(hit) = target.closest(p, &query).map_err(|e| Error::new(e.code()))? else {
                out.push(all);
                continue;
            };
            // The triangles at the corners of the one that was hit.
            let at = mesh.triangle(hit.tri).ok_or_else(bad)?;
            let mut near = vec![hit.tri];
            for v in at {
                let q = mesh.vertex(v).ok_or_else(bad)?;
                let here = bvh.sphere(q, 0.).map_err(failed)?;
                near.extend(here.into_iter().filter(|t| mesh.triangle(*t).is_some_and(|c| c.contains(&v))));
            }
            let cosine = |t: u64| -> Result<f64> {
                let [a, b, c] = corners(mesh, t).ok_or_else(bad)?;
                let (u, v) = ([0, 1, 2].map(|k| b[k] - a[k]), [0, 1, 2].map(|k| c[k] - a[k]));
                let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                let size = fid_num::f::sqrt((n[0] * n[0] + n[1] * n[1]) + n[2] * n[2]).map_err(|_| bad())?;
                let along = (n[0] * direction[0] + n[1] * direction[1]) + n[2] * direction[2];
                // A triangle without an area has no slope.
                Ok(if size > 0. { along.abs() / size } else { 1. })
            };
            let mut least: f64 = 1.;
            for t in &near {
                let c = cosine(*t)?;
                least = if c < least { c } else { least };
            }
            // How much further along the direction the old surface can have been than its displacement.
            let stretch = 1. + 1. / if least > ACROSS { least } else { ACROSS };
            let mut sum = 0.;
            let mut whole_mesh = false;
            for (shift, classes) in shifts.iter().zip(&steps) {
                let mut most = 0.;
                let mut taken = Vec::new();
                let mut take = |t: u64| {
                    let amount = shift.at(t).0;
                    most = if amount > most { amount } else { most };
                };
                near.iter().copied().for_each(&mut take);
                for class in classes {
                    for t in class.bvh.sphere(hit.foot, class.reach * stretch).map_err(failed)? {
                        let t = class.bvh.payload(t).ok_or_else(bad)?;
                        let [a, b, c] = corners(mesh, t).ok_or_else(bad)?;
                        let q = closest_on_triangle(hit.foot, a, b, c).map_err(|e| Error::new(e.code()))?.foot;
                        let d = [0, 1, 2].map(|k| q[k] - hit.foot[k]);
                        let (amount, reach) = shift.at(t);
                        let reach = reach + amount * (stretch - 1.);
                        // With room for the rounding of the distance.
                        if (d[0] * d[0] + d[1] * d[1]) + d[2] * d[2] <= reach * reach * (1. + 1e-9) {
                            take(t);
                            taken.push(t);
                        }
                    }
                }
                for t in taken {
                    let c = cosine(t)?;
                    least = if c < least { c } else { least };
                }
                sum += most + shift.everywhere();
                whole_mesh |= shift.everywhere() > 0.;
            }
            let metres = if sum == 0. {
                0.
            } else if least > ACROSS {
                sum / least
            } else {
                f64::INFINITY
            };
            out.push(Displacement { metres, whole_mesh });
        }
        Ok(out)
    }
}
