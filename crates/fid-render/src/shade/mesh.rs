//! Immutable geometry stays in double precision for picking. Only the vertex
//! shader applies any normal displacement.
use crate::prec::Error;
use fid_types::Digest;
pub use fid_view_state::draw::MeshDisplayMode;
use fid_view_state::draw::{cross, dot, sub, unit, Mesh, Point};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShadeStats {
    pub tri_displayed: u64,
    pub tri_total: u64,
    pub meshlets_culled: u64,
    pub exaggerated: Option<u16>,
}

#[derive(Default)]
pub struct EdgeCache {
    entries: BTreeMap<Digest, Vec<[u32; 2]>>,
}

impl EdgeCache {
    /// Single-sided boundaries and dihedrals of at least 30 degrees.
    pub fn features(&mut self, mesh: &Mesh) -> Result<&[[u32; 2]], Error> {
        let key = mesh.digest();
        if self.entries.len() >= 32 && !self.entries.contains_key(&key) {
            self.entries.pop_first();
        }
        let slot = self.entries.entry(key);
        if let std::collections::btree_map::Entry::Occupied(e) = slot {
            return Ok(e.into_mut());
        }
        let cos_thresh = 30f64.to_radians().cos();
        let tri_n = mesh.triangles.len();
        let mut normals = Vec::with_capacity(tri_n);
        let mut half_edges = Vec::with_capacity(tri_n.saturating_mul(3));
        for (ti, t) in mesh.triangles.iter().enumerate() {
            let [a, b, c] = mesh.triangle(t).ok_or(Error::MeshTooLarge)?.map(|v| v.position);
            normals.push(unit(cross(sub(b, a), sub(c, a))));
            let ti = u32::try_from(ti).map_err(|_| Error::MeshTooLarge)?;
            for i in 0..3 {
                let u = t.corners[i];
                let v = t.corners[(i + 1) % 3];
                let (lo, hi) = if u <= v { (u, v) } else { (v, u) };
                half_edges.push(((u64::from(lo) << 32) | u64::from(hi), ti));
            }
        }
        half_edges.sort_unstable();
        let mut features = Vec::new();
        let mut i = 0;
        while i < half_edges.len() {
            let key = half_edges[i].0;
            let first_n = normals[half_edges[i].1 as usize];
            let mut j = i;
            let mut sharp = false;
            while j < half_edges.len() && half_edges[j].0 == key {
                sharp |= dot(first_n, normals[half_edges[j].1 as usize]) <= cos_thresh;
                j += 1;
            }
            if (j - i) == 1 || sharp {
                features.push([(key >> 32) as u32, key as u32]);
            }
            i = j;
        }
        Ok(slot.or_insert(features))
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
    let mut points = Vec::with_capacity(128 * 3);
    let mut normals = Vec::with_capacity(128);
    for i in 0..groups {
        let first = i * len / groups;
        let end = (i + 1) * len / groups;
        points.clear();
        normals.clear();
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
