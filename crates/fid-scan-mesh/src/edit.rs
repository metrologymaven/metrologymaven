//! Shared geometry and output construction for mesh cleanup and hole filling.
use crate::{
    MeshOp, MeshOpBuilder, MeshOpError, MeshOpOutput, OpParams, ParamsWriter, Registered, TriRef, VerifiedMeshView,
};
use fid_geo_types::Mesh;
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
pub(crate) fn adjacency(n: usize, tris: impl Iterator<Item = Tri>) -> Result<Vec<BTreeSet<usize>>> {
    let mut ring = vec![BTreeSet::new(); n];
    for t in tris {
        for [a, b, _] in sides(t) {
            ring.get_mut(a as usize).ok_or(BAD)?.insert(b as usize);
            ring.get_mut(b as usize).ok_or(BAD)?.insert(a as usize);
        }
    }
    Ok(ring)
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
        if self.deleted.is_empty() && self.vertices.len() as u64 == mesh.vertex_count() {
            let mut attrs = mesh.vertex_attrs().clone();
            if self.vertices.iter().enumerate().any(|(i, p)| mesh.vertex(i as u64) != Some(*p)) {
                attrs.normal = None;
            }
            out.set_vertex_attrs(attrs);
        }
        if self.deleted.is_empty() && self.patches.is_empty() {
            out.set_triangle_attrs(mesh.triangle_attrs().clone());
        }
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
