//! Merging meshes (spec node `SCAN.MESHOP.CUT.MERGE`).
//!
//! The vertices and triangles of the inputs follow one another in the stated order. With a weld
//! tolerance `w > 0` the boundary vertices (of an edge with one triangle, within its own input) that
//! are closer than `w` are joined, directly or through others, and each group becomes its member with
//! the lowest number. A triangle left with two equal corners is dropped and counted.
//!
//! A channel is kept when every input has it. Scanner IDs index the scan origins of their mesh, so
//! they are kept only when all inputs have the same origins.
use crate::edit::{edges, Result, Tri, BAD};
use crate::{
    MeshOp, MeshOpBuilder, MeshOpError, MeshOpOutput, OpParams, ParamsWriter, Registered, TriRef, VerifiedMeshView,
};
use fid_geo_index::PointTree;
use fid_geo_types::{AttributeSet, Mesh, PointBuffer, TriangleAttrs};
use fid_types::Determinism;

/// Counts of one merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeReport {
    /// Vertices and triangles of each input.
    pub inputs: Vec<(u64, u64)>,
    /// Vertices replaced by another one.
    pub welded: u64,
    /// Triangles dropped because two of their corners were joined.
    pub degenerate: u64,
}

struct Params {
    weld: f64,
}
impl OpParams for Params {
    fn write(&self, w: &mut ParamsWriter) -> Result<()> {
        w.f64("weld_tolerance", self.weld)
    }
}

/// The output vertex of every concatenated vertex, the rows kept and the triangles.
struct Plan {
    points: Vec<[f64; 3]>,
    kept: Vec<usize>,
    /// The output point of every point of all inputs, one input after another.
    ids: Vec<u64>,
    triangles: Vec<(Tri, TriRef)>,
}

impl Plan {
    fn new(meshes: &[&Mesh], weld: f64) -> Result<(Plan, MergeReport)> {
        let mut points = Vec::new();
        let mut boundary = Vec::new();
        let mut inputs = Vec::new();
        for m in meshes {
            let first = points.len();
            for i in 0..m.vertex_count() {
                points.push(m.vertex(i).ok_or(BAD)?);
            }
            if weld > 0. {
                let rim = edges(m).into_iter().filter(|(_, t)| t.len() == 1);
                boundary.extend(rim.flat_map(|(e, _)| e).map(|v| first + v as usize));
            }
            inputs.push((m.vertex_count(), m.triangle_count()));
        }
        boundary.sort_unstable();
        boundary.dedup();
        let mut root: Vec<usize> = (0..points.len()).collect();
        if !boundary.is_empty() {
            let rim: Vec<[f64; 3]> = boundary.iter().filter_map(|&v| points.get(v).copied()).collect();
            let buffer = PointBuffer::from_points(&rim);
            let tree = PointTree::build(&buffer, 1).map_err(|_| BAD)?;
            // A tolerance that joins whole stretches of the boundary would take quadratic time.
            let mut left = 1_000_000 + 64 * rim.len();
            for (&v, &p) in boundary.iter().zip(&rim) {
                let near = tree.radius(&buffer, p, weld).map_err(|_| BAD)?;
                left = left.checked_sub(near.len()).ok_or(MeshOpError::Op { code: "scan.mesh.weld_too_large" })?;
                for near in near {
                    let other = *boundary.get(near.index as usize).ok_or(BAD)?;
                    if other < v && near.dist2 < weld * weld {
                        let (a, b) = (find(&mut root, v), find(&mut root, other));
                        // The lowest number is the root of its group.
                        root[a.max(b)] = a.min(b);
                    }
                }
            }
        }
        let roots: Vec<usize> = (0..root.len()).map(|v| find(&mut root, v)).collect();
        let mut ids = vec![0u64; roots.len()];
        let mut plan = Plan { points: Vec::new(), kept: Vec::new(), ids: Vec::new(), triangles: Vec::new() };
        for (v, &r) in roots.iter().enumerate() {
            if r == v {
                ids[v] = plan.points.len() as u64;
                plan.points.push(points[v]);
                plan.kept.push(v);
            } else {
                ids[v] = ids[r];
            }
        }
        let mut degenerate = 0;
        let mut first = 0;
        for (k, m) in meshes.iter().enumerate() {
            for (i, t) in m.triangles().enumerate() {
                let [a, b, c] = t.map(|v| ids.get(first + v as usize).copied().unwrap_or(u64::MAX));
                if a == b || b == c || c == a {
                    degenerate += 1;
                } else {
                    plan.triangles.push(([a, b, c], TriRef::new(k, i as u64)));
                }
            }
            first += m.vertex_count() as usize;
        }
        plan.ids = ids;
        let welded = (roots.len() - plan.kept.len()) as u64;
        Ok((plan, MergeReport { inputs, welded, degenerate }))
    }
}

fn find(root: &mut [usize], mut v: usize) -> usize {
    while root[v] != v {
        root[v] = root[root[v]];
        v = root[v];
    }
    v
}

/// The channel of all inputs one after another, if each has it, at the rows `kept`.
fn join<T: Copy>(meshes: &[&Mesh], channel: impl Fn(&Mesh) -> Option<&[T]>, kept: &[usize]) -> Option<Vec<T>> {
    let mut all = Vec::new();
    for m in meshes {
        all.extend_from_slice(channel(m)?);
    }
    kept.iter().map(|&i| all.get(i).copied()).collect()
}

struct Merge<'p>(&'p Plan);
impl MeshOp for Merge<'_> {
    const ID: &'static str = "mesh.merge_meshes@1";
    const DETERMINISM: Determinism = Determinism::D0;
    type Params = Params;
    fn run(&self, inputs: &[VerifiedMeshView<'_>], _: &Params, out: &mut MeshOpBuilder<'_, '_>) -> Result<()> {
        let meshes: Vec<&Mesh> = inputs.iter().map(VerifiedMeshView::mesh).collect();
        for &p in &self.0.points {
            out.add_vertex(p)?;
        }
        let mut ids = self.0.ids.iter();
        for (k, m) in meshes.iter().enumerate() {
            for (v, &id) in (0..m.vertex_count()).zip(&mut ids) {
                out.stands_for(k, v, id)?;
            }
        }
        for (t, source) in &self.0.triangles {
            out.derive_triangle(&[*source], *t)?;
        }
        let kept = &self.0.kept;
        let origins = |m: &Mesh| m.vertex_attrs().scan_origins.clone();
        let first = meshes.first().map(|m| origins(m)).ok_or(MeshOpError::NoInput)?;
        let one_scan = meshes.iter().all(|m| origins(m) == first);
        let axis = |k: usize| join(&meshes, |m| m.vertex_attrs().normal.as_ref().map(|n| n[k].as_slice()), kept);
        let normal = match (axis(0), axis(1), axis(2)) {
            (Some(x), Some(y), Some(z)) => Some([x, y, z]),
            _ => None,
        };
        let scanner = join(&meshes, |m| m.vertex_attrs().scanner_id.as_deref(), kept).filter(|_| one_scan);
        out.set_vertex_attrs(AttributeSet {
            normal,
            intensity: join(&meshes, |m| m.vertex_attrs().intensity.as_deref(), kept),
            colour: join(&meshes, |m| m.vertex_attrs().colour.as_deref(), kept),
            scan_origins: if scanner.is_some() { first } else { Default::default() },
            scanner_id: scanner,
            timestamp_ns: join(&meshes, |m| m.vertex_attrs().timestamp_ns.as_deref(), kept),
            quality: join(&meshes, |m| m.vertex_attrs().quality.as_deref(), kept),
            grid: None,
        });
        let mut starts = vec![0usize];
        for m in &meshes {
            starts.push(starts.last().copied().unwrap_or(0) + m.triangle_count() as usize);
        }
        let rows: Vec<usize> =
            self.0.triangles.iter().map(|(_, r)| starts.get(r.input).map_or(0, |s| s + r.triangle as usize)).collect();
        out.set_triangle_attrs(TriangleAttrs {
            scanner_id: join(&meshes, |m| m.triangle_attrs().scanner_id.as_deref(), &rows).filter(|_| one_scan),
            quality: join(&meshes, |m| m.triangle_attrs().quality.as_deref(), &rows),
        });
        Ok(())
    }
}

/// `mesh.merge_meshes@1`: at least two meshes in one frame; `weld` in metres, 0 for none.
pub fn merge(inputs: &[VerifiedMeshView<'_>], weld: f64) -> Result<(MeshOpOutput, MergeReport)> {
    if inputs.len() < 2 || !(weld.is_finite() && weld >= 0.) {
        return Err(BAD);
    }
    let meshes: Vec<&Mesh> = inputs.iter().map(VerifiedMeshView::mesh).collect();
    if meshes.iter().any(|m| m.frame() != meshes[0].frame()) {
        return Err(MeshOpError::Op { code: "geo.frame.mismatch" });
    }
    inputs.iter().try_for_each(VerifiedMeshView::poll)?;
    let (plan, report) = Plan::new(&meshes, weld)?;
    Ok((Registered::new(Merge(&plan))?.run(inputs, &Params { weld })?, report))
}
