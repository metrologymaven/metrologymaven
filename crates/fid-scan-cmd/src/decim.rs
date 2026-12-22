//! Thinning and refining meshes (spec node `SCAN.MESHOP.DECIM`).
use super::*;
use fid_scan_mesh::decim::{refine, thin, THINNED_BY};

pub const SPECS: &[Spec] = &[
    Spec {
        id: "mesh.thin",
        title: "Thin a mesh to a triangle count or within a deviation",
        fields: &[("mesh", "id"), ("target_triangles?", "integer"), ("max_deviation?", "number"), ("selection?", "id")],
    },
    Spec {
        id: "mesh.refine",
        title: "Halve the edges of a mesh that are too long",
        fields: &[("mesh", "id"), ("max_edge", "number"), ("selection?", "id")],
    },
];

pub(super) fn run(p: &Project, id: &str, a: &Args) -> Result<Pending> {
    let handle = a.id("mesh")?;
    let view = p.mesh(handle)?;
    let input = view.verified(&view.digest())?;
    let rows = if id == "mesh.thin" { Rows::Points } else { Rows::Faces };
    let mask = p.selection(a, "selection", handle, "scan.mesh.stale_selection", rows)?;
    let selection = mask.map(|m| {
        let bytes: Vec<u8> = m.iter().copied().map(u8::from).collect();
        (m, Digest::from_bytes(digest_bytes(&bytes).0))
    });
    let inputs = a.inputs(handle)?;
    let (out, report) = if id == "mesh.thin" {
        let target = if a.has("target_triangles") { Some(a.int("target_triangles")?) } else { None };
        let deviation = if a.has("max_deviation") { Some(a.num("max_deviation")?) } else { None };
        let (out, r) = thin(input, target, deviation, selection)?;
        let report = obj([
            ("triangles_before", CValue::Num(r.before as f64)),
            ("triangles_after", CValue::Num(r.after as f64)),
            ("stopped", text(r.stop.as_str())),
            // At vertices only: between them the two surfaces can be further apart.
            ("max_vertex_distance", CValue::Num(r.max_distance())),
            ("output_vertices_to_input", CValue::Num(r.output_to_input)),
            ("input_vertices_to_output", CValue::Num(r.input_to_output)),
        ]);
        (out, report)
    } else {
        let out = refine(input, a.num("max_edge")?, selection)?;
        let report = obj([
            ("triangles_before", CValue::Num(view.mesh().triangle_count() as f64)),
            ("triangles_after", CValue::Num(out.mesh().triangle_count() as f64)),
        ]);
        (out, report)
    };
    Ok(Pending { inputs, outputs: vec![Element::DerivedMesh(Box::new(out))], report })
}

impl Project {
    /// How far thinning has moved the surface of a mesh from the one it was made from, at vertices and in
    /// metres: summed over repeated thinning, the largest over the inputs of a merge. `None` for a mesh
    /// that was never thinned. It follows the earlier versions as far as the project still has them.
    pub fn thinned_by(&self, id: Uuid) -> Option<f64> {
        let mut todo = vec![(id, 0.)];
        let mut most: Option<f64> = None;
        let mut steps = 0;
        while let Some((id, below)) = todo.pop() {
            let Some(Element::DerivedMesh(m)) = self.elements.get(&id) else { continue };
            // A version only ever comes from earlier ones; the limit is for a damaged project.
            steps += 1;
            if steps > 10_000 {
                break;
            }
            let mut total = below;
            if m.op().name() == "mesh.thin" {
                let params = fid_canon::parse_with_limits(m.params_json(), 1 << 20, 8).ok();
                if let Some(CValue::Obj(o)) = &params {
                    // Recorded numbers are texts.
                    if let Some(CValue::Str(d)) = o.get(THINNED_BY) {
                        total += d.parse::<f64>().unwrap_or(0.);
                    }
                }
                if most.is_none_or(|d| total > d) {
                    most = Some(total);
                }
            }
            for input in m.inputs() {
                let before =
                    self.elements.iter().find(|(_, e)| matches!(e, Element::DerivedMesh(_)) && e.digest() == *input);
                todo.extend(before.map(|(id, _)| (*id, total)));
            }
        }
        most
    }
}
