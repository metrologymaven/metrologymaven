//! Immutable geometry stays in double precision for picking. Only the vertex
//! shader applies any normal displacement.
use crate::prec::Error;
use fid_types::Digest;
pub use fid_view_state::draw::MeshDisplayMode;
use fid_view_state::draw::{cross, dot, sub, unit, Mesh, Point, Triangle};
use fid_view_state::state::{Camera, Projection};
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShadeStats {
    pub tri_displayed: u64,
    pub tri_total: u64,
    pub meshlets_culled: u64,
    pub exaggerated: Option<u16>,
}

#[derive(Default)]
pub struct EdgeCache {
    entries: BTreeMap<Digest, Edges>,
    /// The digests of the meshes of a scene that its owner has numbered.
    known: Option<(u64, BTreeMap<usize, Digest>)>,
}

/// The edges of a mesh that do not depend on the view.
#[derive(Debug, Default)]
pub struct Edges {
    /// Single-sided boundaries and dihedrals of at least 30 degrees, sorted.
    pub features: Vec<[u32; 2]>,
    /// The unit normal of each triangle.
    normals: Vec<Point>,
    /// The triangle across the edge opposite each corner, or `u32::MAX`.
    beside: Vec<[u32; 3]>,
}

impl Edges {
    /// For each triangle a bit for each edge, named by the opposite corner, where the surface
    /// turns from facing the viewer to facing away: the outline of the mesh in this view.
    pub fn outline(&self, mesh: &Mesh, camera: &Camera) -> Vec<u32> {
        let forward = unit(sub(camera.target_m, camera.eye_m));
        let faces = |(t, n): (&Triangle, &Point)| match camera.projection {
            Projection::Ortho { .. } => dot(*n, forward) < 0.,
            Projection::Perspective { .. } => {
                mesh.triangle(t).is_some_and(|v| dot(*n, sub(camera.eye_m, v[0].position)) > 0.)
            }
        };
        let front: Vec<bool> = mesh.triangles.iter().zip(&self.normals).map(faces).collect();
        let turns = |own: bool, other: u32| front.get(other as usize).is_some_and(|f| *f != own);
        let mask = |(beside, own): (&[u32; 3], &bool)| {
            (0..3).filter(|&k| turns(*own, beside[k])).fold(0, |mask, k| mask | 1 << k)
        };
        self.beside.iter().zip(&front).map(mask).collect()
    }
}

impl EdgeCache {
    /// Single-sided boundaries and dihedrals of at least 30 degrees.
    pub fn features(&mut self, mesh: &Mesh) -> Result<&[[u32; 2]], Error> {
        self.edges(mesh).map(|e| e.features.as_slice())
    }

    /// Says that the next meshes are those of revision `scene`, in order. Meshes of the same
    /// revision are not read again to find their edges.
    pub fn follow(&mut self, scene: Option<u64>) {
        if scene.is_none() || self.known.as_ref().map(|(n, _)| *n) != scene {
            self.known = scene.map(|n| (n, BTreeMap::new()));
        }
    }

    /// The edges of the mesh at a place in the scene that [`EdgeCache::follow`] named.
    pub fn edges_at(&mut self, at: usize, mesh: &Mesh) -> Result<&Edges, Error> {
        let known = self.known.as_ref().and_then(|(_, known)| known.get(&at)).copied();
        let key = known.unwrap_or_else(|| mesh.digest());
        if let Some((_, known)) = &mut self.known {
            known.insert(at, key);
        }
        self.find(key, mesh)
    }

    pub fn edges(&mut self, mesh: &Mesh) -> Result<&Edges, Error> {
        self.find(mesh.digest(), mesh)
    }

    fn find(&mut self, key: Digest, mesh: &Mesh) -> Result<&Edges, Error> {
        if self.entries.len() >= 32 && !self.entries.contains_key(&key) {
            self.entries.pop_first();
        }
        let slot = self.entries.entry(key);
        if let std::collections::btree_map::Entry::Occupied(e) = slot {
            return Ok(e.into_mut());
        }
        let mut edges = BTreeMap::new();
        let mut normals = Vec::with_capacity(mesh.triangles.len());
        // A crease has a vertex for each side at one place, so neighbours are found by place.
        let mut places: HashMap<[u64; 3], u32> = HashMap::with_capacity(mesh.vertices.len());
        let place: Vec<u32> = mesh
            .vertices
            .iter()
            .zip(0..)
            .map(|(v, i)| *places.entry(v.position.map(|x| (x + 0.).to_bits())).or_insert(i))
            .collect();
        let mut sides: HashMap<[u32; 2], (usize, usize)> = HashMap::with_capacity(mesh.triangles.len() * 2);
        let mut beside = vec![[u32::MAX; 3]; mesh.triangles.len()];
        for (at, t) in mesh.triangles.iter().enumerate() {
            let [a, b, c] = mesh.triangle(t).ok_or(Error::MeshTooLarge)?.map(|v| v.position);
            let normal = unit(cross(sub(b, a), sub(c, a)));
            normals.push(normal);
            for i in 0..3 {
                let mut pair = [t.corners[i], t.corners[(i + 1) % 3]];
                pair.sort();
                let side = (at, (i + 2) % 3);
                let mut here = pair.map(|v| place.get(v as usize).copied().unwrap_or(v));
                here.sort();
                if let Some(other) = sides.remove(&here) {
                    beside[at][side.1] = u32::try_from(other.0).unwrap_or(u32::MAX);
                    beside[other.0][other.1] = u32::try_from(at).unwrap_or(u32::MAX);
                } else {
                    sides.insert(here, side);
                }
                let e = edges.entry(pair).or_insert((normal, 0usize, false));
                e.1 += 1;
                e.2 |= dot(e.0, normal) <= 30f64.to_radians().cos();
            }
        }
        let features =
            edges.into_iter().filter_map(|(pair, (_, count, sharp))| (count == 1 || sharp).then_some(pair)).collect();
        Ok(slot.or_insert(Edges { features, normals, beside }))
    }
}

pub fn pick(mesh: &Mesh, primitive: [u32; 2], bary: [f64; 3]) -> Option<Point> {
    if bary.iter().any(|v| !v.is_finite() || *v < 0.) || (bary.iter().sum::<f64>() - 1.0).abs() > 1e-9 {
        return None;
    }
    let tri = mesh.triangles.iter().find(|t| t.id == primitive)?;
    let vertices = mesh.triangle(tri)?;
    Some(std::array::from_fn(|i| (0..3).map(|k| vertices[k].position[i] * bary[k]).sum()))
}

#[derive(Debug, Clone)]
pub struct MeshletChunk {
    pub first: u32,
    pub count: u32,
    pub centre: Point,
    pub radius: f64,
    pub axis: Point,
    pub cone_sin: f64,
}
pub fn meshlets(mesh: &Mesh) -> Result<Vec<MeshletChunk>, Error> {
    let len = mesh.triangles.len();
    if len > u32::MAX as usize / 3 {
        return Err(Error::MeshTooLarge);
    }
    let groups = len.div_ceil(128);
    let mut out = Vec::with_capacity(groups);
    for i in 0..groups {
        let first = i * len / groups;
        let end = (i + 1) * len / groups;
        let mut points = Vec::new();
        let mut normals = Vec::new();
        for t in &mesh.triangles[first..end] {
            let p = mesh.triangle(t).ok_or(Error::MeshTooLarge)?.map(|v| v.position);
            points.extend(p);
            normals.push(unit(cross(sub(p[1], p[0]), sub(p[2], p[0]))));
        }
        let mean = |v: &[Point]| std::array::from_fn(|k| v.iter().map(|p| p[k]).sum::<f64>() / v.len() as f64);
        let centre = mean(&points);
        let radius = points.iter().map(|&p| sub(p, centre)).map(|v| dot(v, v)).fold(0., f64::max).sqrt();
        let axis = unit(mean(&normals));
        let cos = normals.iter().map(|&n| dot(n, axis)).fold(1., f64::min).max(0.);
        out.push(MeshletChunk {
            first: first as u32,
            count: (end - first) as u32,
            centre,
            radius,
            axis,
            cone_sin: (1. - cos * cos).max(0.).sqrt(),
        });
    }
    Ok(out)
}
