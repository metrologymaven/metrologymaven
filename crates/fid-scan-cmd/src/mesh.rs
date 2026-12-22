//! Native mesh-operation adapters. Area thresholds use exact decimal
//! strings in square metres, as the workspace has no canonical area unit.
use super::*;
use fid_scan_mesh::{
    edit::{Action, Params},
    holes::flat::{fill, Shape, Which},
    smooth, MeshOpError, MeshView,
};

pub const SPECS: &[Spec] = &[
    Spec {
        id: "mesh.fill_holes",
        title: "Fill boundary loops below a perimeter",
        fields: &[
            ("mesh", "id"),
            ("max_perimeter", "number"),
            ("shape?", "flat|curvature"),
            ("max_edge_length?", "number"),
        ],
    },
    Spec {
        id: "mesh.fill_hole",
        title: "Fill one identified boundary loop",
        fields: &[
            ("mesh", "id"),
            ("loop_id?", "integer"),
            ("boundary_edge?", "id"),
            ("shape?", "flat|curvature"),
            ("max_edge_length?", "number"),
        ],
    },
    Spec {
        id: "mesh.smooth",
        title: "Smooth a mesh with a displacement bound",
        fields: &[
            ("mesh", "id"),
            ("max_displacement", "number"),
            ("iterations?", "integer"),
            ("lambda?", "number"),
            ("mu?", "number"),
            ("selection?", "id"),
        ],
    },
    Spec {
        id: "mesh.remove_spikes",
        title: "Project spikes onto local planes",
        fields: &[("mesh", "id"), ("threshold", "number"), ("selection?", "id")],
    },
    Spec {
        id: "mesh.remove_noise",
        title: "Remove small edge-connected components",
        fields: &[("mesh", "id"), ("min_triangles?", "integer"), ("min_area?", "string"), ("selection?", "id")],
    },
];
impl From<MeshOpError> for Error {
    fn from(e: MeshOpError) -> Self {
        Error::with(e.code(), e.to_string())
    }
}
impl Project {
    pub fn mesh(&self, id: Uuid) -> Result<MeshView<'_>> {
        match self.elements.get(&id) {
            Some(Element::Mesh(m)) => Ok(MeshView::unflagged(m)),
            Some(Element::DerivedMesh(m)) => Ok(MeshView::of_output(m)?),
            _ => Err(Error::new("scan.mesh.not_found")),
        }
    }
}
fn invalid() -> Error {
    Error::new("scan.mesh.invalid_parameter")
}
pub(super) fn run(p: &Project, id: &str, a: &Args) -> Result<Pending> {
    let handle = a.id("mesh")?;
    let view = p.mesh(handle)?;
    let input = view.verified(&view.digest())?;
    let mask = p.selection(
        a,
        "selection",
        handle,
        "scan.mesh.stale_selection",
        // Noise is removed by component, the rest works on vertices.
        if id == "mesh.remove_noise" { Rows::Faces } else { Rows::Points },
    )?;
    let inputs = a.inputs(handle)?;
    let selection = mask.map(|s| {
        let mut bytes = view.digest().to_bytes().to_vec();
        bytes.extend(s.iter().copied().map(u8::from));
        Digest::from_bytes(digest_bytes(&bytes).0)
    });
    let (output, report) = if matches!(id, "mesh.fill_hole" | "mesh.fill_holes") {
        let shape = if a.string("shape") == Ok("curvature") {
            Shape::Curvature { max_edge_length: a.num("max_edge_length").ok() }
        } else {
            Shape::Flat
        };
        let which = if id == "mesh.fill_holes" {
            Which::Below(a.num("max_perimeter")?)
        } else {
            match (a.has("loop_id"), a.has("boundary_edge")) {
                (true, false) => Which::Loop(a.int("loop_id")?),
                (false, true) => {
                    let selected = p
                        .selection(a, "boundary_edge", handle, "scan.mesh.stale_selection", Rows::Points)?
                        .ok_or_else(invalid)?;
                    if selected.len() as u64 != view.mesh().vertex_count() {
                        return Err(invalid());
                    }
                    let vertices =
                        selected.iter().enumerate().filter_map(|(i, &v)| v.then_some(i as u64)).collect::<Vec<_>>();
                    Which::Edge(vertices.try_into().map_err(|_| invalid())?)
                }
                _ => return Err(invalid()),
            }
        };
        let (out, holes) = fill(input, &Params { action: Action::Fill { which, shape }, selection })?;
        let reports = holes
            .iter()
            .map(|h| {
                obj([
                    ("loop_id", CValue::Num(h.id as f64)),
                    ("perimeter_m", CValue::Num(h.perimeter)),
                    ("area_m2", CValue::Num(h.area)),
                    ("triangles", CValue::Num(h.triangles as f64)),
                    ("shape", text(h.shape.name())),
                ])
            })
            .collect();
        (out, obj([("holes", CValue::Arr(reports))]))
    } else {
        let action = match id {
            "mesh.smooth" => Action::Smooth {
                max_displacement: a.num("max_displacement")?,
                iterations: u32::try_from(a.int("iterations").unwrap_or(10)).map_err(|_| invalid())?,
                lambda: a.num("lambda").unwrap_or(0.5),
                mu: a.num("mu").unwrap_or(-0.53),
            },
            "mesh.remove_spikes" => Action::Spikes { threshold: a.num("threshold")? },
            "mesh.remove_noise" => Action::Noise {
                min_triangles: a.int("min_triangles").ok(),
                min_area: a.string("min_area").ok().map(|s| s.parse::<f64>().map_err(|_| invalid())).transpose()?,
            },
            _ => return Err(invalid()),
        };
        let (out, r) = smooth::run(input, &Params { action, selection }, mask)?;
        (
            out,
            obj([
                ("max_displacement", CValue::Num(r.max_displacement)),
                ("rms_displacement", CValue::Num(r.rms_displacement)),
                ("relocated", CValue::Num(r.relocated as f64)),
                ("components_removed", CValue::Num(r.components_removed as f64)),
                ("triangles_removed", CValue::Num(r.triangles_removed as f64)),
            ]),
        )
    };
    Ok(Pending { inputs, outputs: vec![Element::DerivedMesh(Box::new(output))], report })
}
