//! Native mesh-operation adapters. Area thresholds use exact decimal
//! strings in square metres, as the workspace has no canonical area unit.
use super::*;
use fid_geo_sel::{Domain, EntityId, IndexSetBuilder, Selection, SelectionBody};
use fid_geo_types::digest_mesh;
use fid_scan_mesh::cut::invert::{self, InvertNormals};
use fid_scan_mesh::{
    edit::{Action, Params},
    holes::flat::{fill, Shape, Which},
    smooth, MeshOpError, MeshView,
};
use fid_scan_mesh::{InvertParams, Registered};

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
        id: "mesh.invert_normals",
        title: "Turn the triangles of a mesh or of a selection round",
        fields: &[("mesh", "id"), ("selection?", "id")],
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
        let view = match self.elements.get(&id) {
            Some(Element::Mesh(m)) => {
                let shifts = self.effects.get(&id).map_or(&[][..], |m| &m.shifts);
                MeshView::unflagged(m).displaced_by(shifts)
            }
            Some(Element::DerivedMesh(m)) => MeshView::of_output(m)?,
            _ => return Err(Error::new("scan.mesh.not_found")),
        };
        Ok(match self.cancel.0.as_deref() {
            Some(cancelled) => view.asking(cancelled),
            None => view,
        })
    }
}
pub(super) fn hole_row(h: &fid_scan_mesh::holes::flat::Hole) -> CValue {
    obj([
        ("loop_id", CValue::Num(h.id as f64)),
        ("perimeter_m", CValue::Num(h.perimeter)),
        ("area_m2", CValue::Num(h.area)),
        ("triangles", CValue::Num(h.triangles as f64)),
        ("shape", text(h.shape.name())),
    ])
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
        // Noise is removed by component and triangles are turned; the rest works on vertices.
        if matches!(id, "mesh.remove_noise" | "mesh.invert_normals") { Rows::Faces } else { Rows::Points },
    )?;
    let inputs = a.inputs(handle)?;
    let selection = mask.map(|s| {
        let mut bytes = view.digest().to_bytes().to_vec();
        bytes.extend(s.iter().copied().map(u8::from));
        Digest::from_bytes(digest_bytes(&bytes).0)
    });
    if id == "mesh.invert_normals" {
        let whole = view.mesh();
        let params = match mask {
            None => InvertParams::whole(),
            Some(mask) => {
                let mut set = IndexSetBuilder::new(Domain::Triangles, whole.triangle_count());
                for (i, _) in mask.iter().enumerate().filter(|(_, m)| **m) {
                    set.push(i as u64).map_err(|_| invalid())?;
                }
                let body = SelectionBody::IndexSet(set.finish());
                InvertParams::from_selection(
                    &Selection::new(EntityId::from_bytes(*handle.as_bytes()), digest_mesh(whole), body),
                    whole,
                )?
            }
        };
        let plan = invert::plan(whole, &params)?;
        let normals = if whole.vertex_attrs().normal.is_some() { plan.vertex_count() } else { 0 };
        let report = obj([
            ("inverted_triangles", CValue::Num(plan.triangle_count() as f64)),
            ("negated_normals", CValue::Num(normals as f64)),
        ]);
        let output = Registered::new(InvertNormals)?.run(&[input], &params)?;
        return Ok(Pending { inputs, outputs: vec![Element::DerivedMesh(Box::new(output))], report, effect: None });
    }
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
                _ => return Err(Error::with("scan.mesh.invalid_parameter", "give either --loop or --edge".into())),
            }
        };
        let (out, holes) = fill(input, &Params { action: Action::Fill { which, shape }, selection })?;
        let reports = holes.iter().map(hole_row).collect();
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
            "mesh.remove_noise" if !a.has("min_triangles") && !a.has("min_area") => {
                return Err(Error::with(
                    "scan.mesh.invalid_parameter",
                    "give min_triangles or min_area: smaller pieces are removed".into(),
                ));
            }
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
    Ok(Pending { inputs, outputs: vec![Element::DerivedMesh(Box::new(output))], report, effect: None })
}
