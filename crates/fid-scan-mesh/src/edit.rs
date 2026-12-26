//! Shared geometry and output construction for mesh cleanup and hole filling.
use crate::{
    MeshOp, MeshOpBuilder, MeshOpError, MeshOpOutput, OpParams, ParamsWriter, Registered, TriRef, VerifiedMeshView,
};
use fid_geo_types::{AttributeSet, Mesh, TriangleAttrs};
use fid_types::{Determinism, Digest};
use std::collections::{BTreeMap, BTreeSet};
pub(crate) type V = [f64; 3];
pub(crate) type Tri = [u64; 3];
pub(crate) type Result<T> = std::result::Result<T, MeshOpError>;
pub(crate) const BAD: MeshOpError = MeshOpError::Op { code: "scan.mesh.invalid_parameter" };
pub(crate) const STALE: MeshOpError = MeshOpError::Op { code: "scan.mesh.stale_selection" };
pub(crate) fn sub(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] - b[i])
}
pub(crate) fn add(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] + b[i])
}
pub(crate) fn scale(v: V, s: f64) -> V {
    v.map(|x| x * s)
}
pub(crate) fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub(crate) fn norm(v: V) -> Result<f64> {
    fid_num::f::sqrt(dot(v, v)).map_err(|_| MeshOpError::NonFinite)
}
pub(crate) fn cross(a: V, b: V) -> V {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub(crate) fn point(v: &[V], i: u64) -> Result<V> {
    v.get(i as usize).copied().ok_or(BAD)
}
pub(crate) fn normal(v: &[V], [a, b, c]: Tri) -> Result<V> {
    let p = point(v, a)?;
    Ok(cross(sub(point(v, b)?, p), sub(point(v, c)?, p)))
}
pub(crate) fn area(v: &[V], t: Tri) -> Result<f64> {
    Ok(norm(normal(v, t)?)? / 2.)
}
pub(crate) fn edge(a: u64, b: u64) -> [u64; 2] {
    [a.min(b), a.max(b)]
}
pub(crate) fn sides([a, b, c]: Tri) -> [Tri; 3] {
    [[a, b, c], [b, c, a], [c, a, b]]
}
pub(crate) fn vertices(mesh: &Mesh) -> Result<Vec<V>> {
    (0..mesh.vertex_count()).map(|i| mesh.vertex(i).ok_or(BAD)).collect()
}
pub(crate) struct Adjacency {
    offsets: Vec<usize>,
    nbrs: Vec<usize>,
}
impl Adjacency {
    #[inline]
    pub(crate) fn neighbors(&self, i: usize) -> &[usize] {
        let start = self.offsets[i];
        let end = self.offsets[i + 1];
        &self.nbrs[start..end]
    }
    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }
}
pub(crate) fn adjacency(n: usize, tris: impl Iterator<Item = Tri>) -> Result<Adjacency> {
    let mut pairs = Vec::new();
    for t in tris {
        for [a, b, _] in sides(t) {
            let a = a as usize;
            let b = b as usize;
            if a >= n || b >= n {
                return Err(BAD);
            }
            pairs.push((a, b));
            pairs.push((b, a));
        }
    }
    pairs.sort_unstable();
    pairs.dedup();
    let mut offsets = vec![0usize; n + 1];
    let mut nbrs = Vec::with_capacity(pairs.len());
    for &(u, v) in &pairs {
        offsets[u + 1] += 1;
        nbrs.push(v);
    }
    for i in 0..n {
        offsets[i + 1] += offsets[i];
    }
    Ok(Adjacency { offsets, nbrs })
}
pub(crate) fn edge_list(mesh: &Mesh) -> Vec<([u64; 2], usize)> {
    let mut out = Vec::with_capacity((mesh.triangle_count() as usize).saturating_mul(3));
    for (i, t) in mesh.triangles().enumerate() {
        for [a, b, _] in sides(t) {
            out.push((edge(a, b), i));
        }
    }
    out.sort_unstable();
    out
}
pub(crate) fn edges(mesh: &Mesh) -> BTreeMap<[u64; 2], Vec<usize>> {
    let mut map = BTreeMap::<_, Vec<_>>::new();
    for (i, t) in mesh.triangles().enumerate() {
        for [a, b, _] in sides(t) {
            map.entry(edge(a, b)).or_default().push(i);
        }
    }
    map
}
pub(crate) fn positive(x: f64) -> bool {
    x > 0. && x.is_finite()
}

/// Synthetic patch rows have no acquisition provenance. Dense channels
/// retain every original row. New rows use these missing-value markers,
/// zero intensity and black RGB. The operation's synthesized-triangle flags
/// distinguish generated data even if a scanner used the same numeric code.
pub const NO_SCANNER: u32 = u32::MAX;
pub const NO_TIMESTAMP: i64 = i64::MIN;
pub const NO_QUALITY: u16 = u16::MAX;

fn gather<T: Copy>(channel: &Option<Vec<T>>, kept: &[usize], added: usize, missing: T) -> Option<Vec<T>> {
    let source = channel.as_ref()?;
    let mut rows = Vec::with_capacity(kept.len() + added);
    rows.extend(kept.iter().map(|&row| source[row]));
    rows.resize(kept.len() + added, missing);
    Some(rows)
}

pub(crate) struct Plan {
    pub vertices: Vec<V>,
    pub deleted: BTreeSet<usize>,
    pub relocated: BTreeSet<u64>,
    pub patches: Vec<Tri>,
}
impl Plan {
    pub fn new(mesh: &Mesh) -> Result<Self> {
        Ok(Self {
            vertices: vertices(mesh)?,
            deleted: BTreeSet::new(),
            relocated: BTreeSet::new(),
            patches: Vec::new(),
        })
    }
    fn attributes(&self, mesh: &Mesh, kept: &[usize]) -> Result<AttributeSet> {
        let source = mesh.vertex_attrs();
        let original = mesh.vertex_count() as usize;
        let new = self.vertices.len().checked_sub(original).ok_or(BAD)?;
        let normal = if source.normal.is_some() {
            // Keep the exact source normal for each retained, unmoved vertex.
            // Moved and inserted vertices use incident area-weighted normals.
            let mut sums = vec![[0.; 3]; self.vertices.len()];
            for t in mesh
                .triangles()
                .enumerate()
                .filter_map(|(i, t)| (!self.deleted.contains(&i)).then_some(t))
                .chain(self.patches.iter().copied())
            {
                let n = normal(&self.vertices, t)?;
                for v in t {
                    sums[v as usize] = add(sums[v as usize], n);
                }
            }
            let mut columns = std::array::from_fn(|_| Vec::with_capacity(kept.len() + new));
            for i in kept.iter().copied().chain(original..self.vertices.len()) {
                let before = source.normal_at(i as u64);
                let n = if mesh.vertex(i as u64) == Some(self.vertices[i]) {
                    before.ok_or(BAD)?
                } else {
                    let len = norm(sums[i])?;
                    if len > 0. {
                        scale(sums[i], 1. / len)
                    } else {
                        before.ok_or(BAD)?
                    }
                };
                for (column, value) in columns.iter_mut().zip(n) {
                    column.push(value);
                }
            }
            Some(columns)
        } else {
            None
        };
        Ok(AttributeSet {
            normal,
            intensity: gather(&source.intensity, kept, new, 0.),
            colour: gather(&source.colour, kept, new, [0; 3]),
            scanner_id: gather(&source.scanner_id, kept, new, NO_SCANNER),
            timestamp_ns: gather(&source.timestamp_ns, kept, new, NO_TIMESTAMP),
            quality: gather(&source.quality, kept, new, NO_QUALITY),
            scan_origins: source.scan_origins.clone(),
            grid: if kept.len() == original && new == 0 { source.grid } else { None },
        })
    }

    fn write(&self, mesh: &Mesh, out: &mut MeshOpBuilder<'_, '_>) -> Result<()> {
        let mut used = vec![self.deleted.is_empty(); self.vertices.len()];
        if !self.deleted.is_empty() {
            for (i, t) in mesh.triangles().enumerate() {
                if !self.deleted.contains(&i) {
                    for j in t {
                        used[j as usize] = true;
                    }
                }
            }
        }
        let mut ids = vec![0; used.len()];
        for (i, &p) in self.vertices.iter().enumerate() {
            if used[i] {
                ids[i] = out.add_vertex(p)?;
            }
        }
        for (i, t) in mesh.triangles().enumerate() {
            if self.deleted.contains(&i) {
                continue;
            }
            let tri = t.map(|x| ids[x as usize]);
            if t.iter().any(|j| self.relocated.contains(j)) {
                out.create_triangle(tri)?;
            } else {
                out.derive_triangle(&[TriRef::new(0, i as u64)], tri)?;
            }
        }
        for &t in &self.patches {
            out.create_triangle(t)?;
        }
        let kept = (0..mesh.vertex_count() as usize).filter(|&i| used[i]).collect::<Vec<_>>();
        out.set_vertex_attrs(self.attributes(mesh, &kept)?);
        let kept = (0..mesh.triangle_count() as usize).filter(|i| !self.deleted.contains(i)).collect::<Vec<_>>();
        let attrs = mesh.triangle_attrs();
        out.set_triangle_attrs(TriangleAttrs {
            scanner_id: gather(&attrs.scanner_id, &kept, self.patches.len(), NO_SCANNER),
            quality: gather(&attrs.quality, &kept, self.patches.len(), NO_QUALITY),
        });
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub enum Action {
    Smooth { max_displacement: f64, iterations: u32, lambda: f64, mu: f64 },
    Spikes { threshold: f64 },
    Noise { min_triangles: Option<u64>, min_area: Option<f64> },
    Fill { which: crate::holes::flat::Which, shape: crate::holes::flat::Shape },
}
pub struct Params {
    pub action: Action,
    pub selection: Option<Digest>,
}
impl OpParams for Params {
    fn write(&self, w: &mut ParamsWriter) -> Result<()> {
        match self.action {
            Action::Smooth { max_displacement, iterations, lambda, mu } => {
                w.f64("max_displacement", max_displacement)?;
                w.u64("iterations", iterations as u64)?;
                w.f64("lambda", lambda)?;
                w.f64("mu", mu)?;
            }
            Action::Spikes { threshold } => w.f64("threshold", threshold)?,
            Action::Noise { min_triangles, min_area } => {
                if let Some(n) = min_triangles {
                    w.u64("min_triangles", n)?;
                }
                if let Some(a) = min_area {
                    w.f64("min_area", a)?;
                }
            }
            Action::Fill { which, shape } => {
                which.write(w)?;
                shape.write(w)?;
            }
        }
        if let Some(d) = self.selection {
            w.str("selection", d.as_str())?;
        }
        Ok(())
    }
}

macro_rules! operation {
    ($op:ident,$id:literal) => {
        struct $op<'a>(&'a Plan);
        impl MeshOp for $op<'_> {
            const ID: &'static str = $id;
            const DETERMINISM: Determinism = Determinism::D0;
            type Params = Params;
            fn run(&self, inputs: &[VerifiedMeshView<'_>], _: &Params, out: &mut MeshOpBuilder<'_, '_>) -> Result<()> {
                self.0.write(inputs.first().ok_or(MeshOpError::NoInput)?.mesh(), out)
            }
        }
    };
}
operation!(Smooth, "mesh.smooth@1");
operation!(Spikes, "mesh.remove_spikes@1");
operation!(Noise, "mesh.remove_noise@1");
operation!(FillOne, "mesh.fill_hole@1");
operation!(FillMany, "mesh.fill_holes@1");

pub(crate) fn publish(input: VerifiedMeshView<'_>, params: &Params, plan: &Plan) -> Result<MeshOpOutput> {
    match params.action {
        Action::Smooth { .. } => Registered::new(Smooth(plan))?.run(&[input], params),
        Action::Spikes { .. } => Registered::new(Spikes(plan))?.run(&[input], params),
        Action::Noise { .. } => Registered::new(Noise(plan))?.run(&[input], params),
        Action::Fill { which: crate::holes::flat::Which::Below(_), .. } => {
            Registered::new(FillMany(plan))?.run(&[input], params)
        }
        Action::Fill { .. } => Registered::new(FillOne(plan))?.run(&[input], params),
    }
}
