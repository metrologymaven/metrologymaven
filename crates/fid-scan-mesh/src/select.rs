//! Geometric triangle selections, delete and isolate (spec node `SCAN.MESHOP.SEL`).
//!
//! Every function returns one flag per triangle, computed on the CPU from the mesh and the stated
//! parameters only.
//!
//! - [`patch`]: grows from a seed over edges whose two triangles make an angle of at most the
//!   threshold (the angle between their normals, 0 when flat). Triangles are neighbours when they
//!   share two vertex numbers. A triangle without a normal is not entered.
//! - [`curvature`]: the mean curvature of a vertex by the cotangent formula of the discrete
//!   Laplacian with Voronoi areas, in 1/m, positive where the surface is convex seen from outside. A
//!   triangle has the mean of its three vertices. A vertex on a boundary or of a triangle without
//!   area has no estimate, and its triangles are never selected.
//! - [`near`]: triangles whose centroid is at most a distance from a reference.
//! - [`visible`]: selected triangles that are the first hit of the view ray through their centroid
//!   (ties: lowest number).
use crate::edit::{add, dot, edges, norm, normal, scale, sides, sub, vertices, Result, BAD, V};
use crate::{
    MeshOp, MeshOpBuilder, MeshOpError, MeshOpOutput, OpParams, ParamsWriter, Registered, TriRef, VerifiedMeshView,
};
use fid_geo_index::{PrimitiveBvh, RayShear};
use fid_geo_types::{Mesh, TriangleAttrs};
use fid_types::{Determinism, Digest};

fn unit(v: V) -> Option<V> {
    let len = norm(v).ok()?;
    (len > 0.).then(|| scale(v, 1. / len))
}
fn angle(a: V, b: V) -> Result<f64> {
    let c = fid_num::f::total_clamp(dot(a, b), -1., 1.).map_err(|_| MeshOpError::NonFinite)?;
    fid_num::f::acos(c).map_err(|_| MeshOpError::NonFinite)
}

/// `mesh.select_patch@1`: `max_dihedral` in radians.
pub fn patch(mesh: &Mesh, seed: u64, max_dihedral: f64) -> Result<Vec<bool>> {
    if seed >= mesh.triangle_count() {
        return Err(MeshOpError::Op { code: "scan.mesh.invalid_index" });
    }
    if !(0. ..=core::f64::consts::PI).contains(&max_dihedral) {
        return Err(BAD);
    }
    let v = vertices(mesh)?;
    let normals = mesh.triangles().map(|t| Ok(unit(normal(&v, t)?))).collect::<Result<Vec<_>>>()?;
    let mut around = vec![Vec::new(); normals.len()];
    for (_, list) in edges(mesh) {
        for &a in &list {
            around[a].extend(list.iter().copied().filter(|&b| b != a));
        }
    }
    let mut chosen = vec![false; normals.len()];
    let mut level = vec![seed as usize];
    chosen[seed as usize] = true;
    while !level.is_empty() {
        let mut next = Vec::new();
        for &a in &level {
            for &b in &around[a] {
                if let (false, Some(m), Some(n)) = (chosen[b], normals[a], normals[b]) {
                    if angle(m, n)? <= max_dihedral {
                        chosen[b] = true;
                        next.push(b);
                    }
                }
            }
        }
        next.sort_unstable();
        level = next;
    }
    Ok(chosen)
}

/// The signed mean curvature of every vertex in 1/m.
pub fn mean_curvature(mesh: &Mesh) -> Result<Vec<Option<f64>>> {
    let v = vertices(mesh)?;
    let mut sums = vec![[0.; 3]; v.len()];
    let mut normals = vec![[0.; 3]; v.len()];
    let mut areas = vec![0.; v.len()];
    let mut open = vec![false; v.len()];
    for (e, t) in edges(mesh) {
        if t.len() != 2 {
            for i in e {
                open[i as usize] = true;
            }
        }
    }
    for t in mesh.triangles() {
        let n = normal(&v, t)?;
        let twice = norm(n)?;
        if twice <= 0. {
            t.iter().for_each(|&i| open[i as usize] = true);
            continue;
        }
        // The cotangent at each corner, and whether the triangle is obtuse somewhere.
        let at = |i: u64| v[i as usize];
        let cot = sides(t).map(|[a, b, c]| dot(sub(at(b), at(a)), sub(at(c), at(a))) / twice);
        let obtuse = cot.iter().any(|c| *c < 0.);
        for (k, [a, b, c]) in sides(t).into_iter().enumerate() {
            let (ab, ac) = (sub(at(a), at(b)), sub(at(a), at(c)));
            // The edge a-b is opposite c, the edge a-c opposite b.
            let (cb, cc) = (cot[(k + 1) % 3], cot[(k + 2) % 3]);
            let i = a as usize;
            sums[i] = add(sums[i], add(scale(ab, cc), scale(ac, cb)));
            normals[i] = add(normals[i], n);
            areas[i] += if !obtuse {
                (dot(ab, ab) * cc + dot(ac, ac) * cb) / 8.
            } else if cot[k] < 0. {
                twice / 4.
            } else {
                twice / 8.
            };
        }
    }
    (0..v.len())
        .map(|i| {
            if open[i] || areas[i] <= 0. {
                return Ok(None);
            }
            // |Laplacian| = 2 H and the sum is 2 A times the Laplacian.
            let h = norm(sums[i])? / (4. * areas[i]);
            Ok(Some(if dot(sums[i], normals[i]) < 0. { 0. - h } else { h }))
        })
        .collect()
}

/// `mesh.select_curvature@1`: `min` and `max` in 1/m.
pub fn curvature(mesh: &Mesh, min: f64, max: f64) -> Result<Vec<bool>> {
    if !(min.is_finite() && max.is_finite() && min <= max) {
        return Err(BAD);
    }
    let h = mean_curvature(mesh)?;
    Ok(mesh
        .triangles()
        .map(|t| match t.map(|i| h.get(i as usize).copied().flatten()) {
            [Some(a), Some(b), Some(c)] => (min..=max).contains(&((a + b + c) / 3.)),
            _ => false,
        })
        .collect())
}

fn centroid(v: &[V], t: [u64; 3]) -> Result<V> {
    let get = |i: u64| v.get(i as usize).copied().ok_or(BAD);
    Ok(scale(add(add(get(t[0])?, get(t[1])?), get(t[2])?), 1. / 3.))
}

/// `mesh.select_on_surface@1`: `distance_to` gives the distance of a point from the reference, or
/// `None` when it is farther than `distance` metres.
pub fn near(mesh: &Mesh, distance: f64, distance_to: &dyn Fn(V) -> Result<Option<f64>>) -> Result<Vec<bool>> {
    if !(distance.is_finite() && distance >= 0.) {
        return Err(BAD);
    }
    let v = vertices(mesh)?;
    mesh.triangles().map(|t| Ok(distance_to(centroid(&v, t)?)?.is_some_and(|d| d <= distance))).collect()
}

/// Where the view rays come from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Camera {
    /// All rays start at a point (metres).
    Perspective { eye: V },
    /// All rays have one direction (any length above zero).
    Orthographic { direction: V },
}

/// `mesh.select_visible@1`: the triangles of `chosen` that `camera` sees.
pub fn visible(mesh: &Mesh, chosen: &[bool], camera: &Camera) -> Result<Vec<bool>> {
    if chosen.len() as u64 != mesh.triangle_count() {
        return Err(crate::edit::STALE);
    }
    let v = vertices(mesh)?;
    let ids: Vec<u64> = (0..mesh.triangle_count()).collect();
    let bvh = PrimitiveBvh::build(mesh, &ids, 1).map_err(|e| MeshOpError::Op { code: e.code() })?;
    let bounds = mesh.aabb().map_err(MeshOpError::Geometry)?;
    let size = norm(sub(bounds.max(), bounds.min()))?;
    let mut out = vec![false; chosen.len()];
    for (i, t) in mesh.triangles().enumerate() {
        if !chosen[i] {
            continue;
        }
        let c = centroid(&v, t)?;
        let (eye, to) = match camera {
            Camera::Perspective { eye } => (*eye, sub(c, *eye)),
            Camera::Orthographic { direction } => {
                let d = unit(*direction).ok_or(BAD)?;
                (sub(c, scale(d, 2. * size)), scale(d, 2. * size))
            }
        };
        if !to.iter().all(|x| x.is_finite()) {
            return Err(BAD);
        }
        // The ray parameter is 1 at the centroid.
        let Some(shear) = RayShear::new(to) else { return Err(BAD) };
        let mut first: Option<(f64, u64)> = None;
        for k in bvh.ray(eye, to, 0., 1.0 + 1e-9).map_err(|e| MeshOpError::Op { code: e.code() })? {
            let Some(q) = mesh.triangle(k) else { return Err(BAD) };
            if let Some(s) = shear.hit(eye, q.map(|j| v[j as usize])) {
                // A hit at the centroid's own depth is the triangle itself or one lying on it.
                let s = if (s - 1.).abs() <= 1e-12 { 1. } else { s };
                if s > 0. && first.is_none_or(|f| s < f.0) {
                    first = Some((s, k));
                }
            }
        }
        out[i] = first.is_some_and(|f| f.1 == i as u64);
    }
    Ok(out)
}

// ------------------------------------------------------------------ delete and isolate

struct Params {
    selection: Digest,
    /// Keep or remove, for the operation that does either.
    mode: Option<&'static str>,
}
impl OpParams for Params {
    fn write(&self, w: &mut ParamsWriter) -> Result<()> {
        if let Some(mode) = self.mode {
            w.str("mode", mode)?;
        }
        w.str("selection", self.selection.as_str())
    }
}

/// The triangles kept.
struct Keep<'a, const OP: u8>(&'a [bool]);
impl<const OP: u8> MeshOp for Keep<'_, OP> {
    const ID: &'static str = match OP {
        0 => "mesh.isolate_selection@1",
        1 => "mesh.delete_selection@1",
        _ => "mesh.cut_selection@1",
    };
    const DETERMINISM: Determinism = Determinism::D0;
    type Params = Params;
    fn run(&self, inputs: &[VerifiedMeshView<'_>], _: &Params, out: &mut MeshOpBuilder<'_, '_>) -> Result<()> {
        let mesh = inputs.first().ok_or(MeshOpError::NoInput)?.mesh();
        let kept: Vec<usize> = (0..self.0.len()).filter(|&i| self.0[i]).collect();
        let mut used = vec![false; mesh.vertex_count() as usize];
        for &i in &kept {
            for v in mesh.triangle(i as u64).ok_or(BAD)? {
                *used.get_mut(v as usize).ok_or(BAD)? = true;
            }
        }
        // Vertices keep their order, so the channels can follow them.
        for v in (0..used.len()).filter(|&v| used[v]) {
            out.copy_vertex(0, v as u64)?;
        }
        for &i in &kept {
            out.copy_triangle(TriRef::new(0, i as u64))?;
        }
        let rows: Vec<usize> = (0..used.len()).filter(|&v| used[v]).collect();
        out.set_vertex_attrs(crate::cut::plane::pick_rows(mesh.vertex_attrs(), &rows)?);
        let attrs = mesh.triangle_attrs();
        out.set_triangle_attrs(TriangleAttrs {
            scanner_id: crate::cut::plane::pick(&attrs.scanner_id, kept.iter().copied()),
            quality: crate::cut::plane::pick(&attrs.quality, kept.iter().copied()),
        });
        Ok(())
    }
}

/// The command that leaves out triangles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutOut {
    /// `mesh.isolate_selection@1`.
    Isolate,
    /// `mesh.delete_selection@1`.
    Delete,
    /// `mesh.cut_selection@1`, keeping the selection or what is not selected.
    Cut { keep: bool },
}

/// Runs `op`. `selection` is the digest the record names the selection by.
pub fn cut_out(input: VerifiedMeshView<'_>, chosen: &[bool], op: CutOut, selection: Digest) -> Result<MeshOpOutput> {
    if chosen.len() as u64 != input.mesh().triangle_count() {
        return Err(MeshOpError::Op { code: "geo.selection.stale" });
    }
    let keep = matches!(op, CutOut::Isolate | CutOut::Cut { keep: true });
    let kept: Vec<bool> = chosen.iter().map(|&c| c == keep).collect();
    if !kept.contains(&true) {
        return Err(MeshOpError::Op { code: "scan.mesh.empty_result" });
    }
    let mode = matches!(op, CutOut::Cut { .. }).then_some(if keep { "keep" } else { "remove" });
    let params = Params { selection, mode };
    match op {
        CutOut::Isolate => Registered::new(Keep::<0>(&kept))?.run(&[input], &params),
        CutOut::Delete => Registered::new(Keep::<1>(&kept))?.run(&[input], &params),
        CutOut::Cut { .. } => Registered::new(Keep::<2>(&kept))?.run(&[input], &params),
    }
}
