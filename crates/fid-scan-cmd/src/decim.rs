//! Thinning and refining meshes (spec node `SCAN.MESHOP.DECIM`).
use super::*;
use fid_scan_mesh::decim::{refine, thin};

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

/// Most threads that measure a thinned mesh.
const MAX_WORKERS: usize = 8;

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
        let threads = std::thread::available_parallelism().map_or(1, usize::from).min(MAX_WORKERS);
        let (out, r) = thin(input, target, deviation, selection, threads)?;
        let report = obj([
            ("triangles_before", CValue::Num(r.before as f64)),
            ("triangles_after", CValue::Num(r.after as f64)),
            ("stopped", text(r.stop.as_str())),
            // At vertices only: between them the two surfaces can be further apart.
            ("max_vertex_distance", CValue::Num(r.max_distance())),
            // A bound for every place of the input surface.
            ("max_surface_distance", CValue::Num(r.surface_distance())),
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
    Ok(Pending { inputs, outputs: vec![Element::DerivedMesh(Box::new(out))], report, effect: None })
}
