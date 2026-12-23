//! Plane and curve cuts, clips and merges of meshes (spec nodes `SCAN.MESHOP.CUT.PLANE`, `CURVE` and
//! `MERGE`).
//!
//! An oriented box is `--rotation`, nine numbers by row, `--translation`, its centre in metres, and
//! `--half-extents`.
use super::*;
use fid_scan_mesh::{
    cut::{
        curve::{cut_curve, new_rims, Curve, Side as Of},
        merge::merge,
        plane::{clip_box, clip_halfspace, cut_plane, CutBox, CutPlane, Side},
    },
    select::{cut_out, CutOut},
    MeshOpOutput, VerifiedMeshView,
};

pub const SPECS: &[Spec] = &[
    Spec {
        id: "mesh.cut_plane",
        title: "Cut a mesh along a plane",
        fields: &[("mesh", "id"), ("point", "numbers"), ("normal", "numbers"), ("side", "positive|negative|both")],
    },
    Spec {
        id: "mesh.clip_halfspace",
        title: "Keep the part of a mesh behind a plane",
        fields: &[("mesh", "id"), ("point", "numbers"), ("normal", "numbers")],
    },
    Spec {
        id: "mesh.clip_box",
        title: "Keep the part of a mesh inside a box",
        fields: &[
            ("mesh", "id"),
            ("min?", "numbers"),
            ("max?", "numbers"),
            ("rotation?", "numbers"),
            ("translation?", "numbers"),
            ("half_extents?", "numbers"),
        ],
    },
    Spec {
        id: "mesh.merge_meshes",
        title: "Merge meshes and weld their boundaries",
        fields: &[("meshes", "ids"), ("weld_tolerance?", "number")],
    },
    Spec {
        id: "mesh.cut_curve",
        title: "Cut a mesh along a closed curve projected onto it",
        fields: &[("mesh", "id"), ("polyline", "numbers"), ("direction", "numbers"), ("side", "inside|outside|both")],
    },
    Spec {
        id: "mesh.cut_selection",
        title: "Cut a selection out of a mesh and report the new edge",
        fields: &[("mesh", "id"), ("selection", "id"), ("mode", "keep|remove")],
    },
];

fn invalid() -> Error {
    Error::new("scan.mesh.invalid_parameter")
}
fn three(a: &Args, key: &str) -> Result<[f64; 3]> {
    a.numbers(key)?.try_into().map_err(|_| {
        Error::with("scan.mesh.invalid_parameter", format!("--{} needs three numbers", key.replace('_', "-")))
    })
}
fn verified(p: &Project, id: Uuid) -> Result<VerifiedMeshView<'_>> {
    let view = p.mesh(id)?;
    let digest = view.digest();
    Ok(view.verified(&digest)?)
}
fn counts(vertices: u64, triangles: u64) -> CValue {
    obj([("vertices", CValue::Num(vertices as f64)), ("triangles", CValue::Num(triangles as f64))])
}
fn made(inputs: Vec<Uuid>, outputs: Vec<MeshOpOutput>) -> Pending {
    let rows = outputs.iter().map(|o| counts(o.mesh().vertex_count(), o.mesh().triangle_count())).collect();
    let outputs = outputs.into_iter().map(|o| Element::DerivedMesh(Box::new(o))).collect();
    Pending { inputs, outputs, report: obj([("meshes", CValue::Arr(rows))]), effect: None }
}

fn bounds(a: &Args) -> Result<CutBox> {
    let given = ["min", "max", "rotation", "translation", "half_extents"].map(|k| a.has(k));
    match given {
        [true, true, false, false, false] => Ok(CutBox::aligned(three(a, "min")?, three(a, "max")?)?),
        [false, false, true, true, true] => {
            let t: [f64; 9] = a
                .numbers("rotation")?
                .try_into()
                .map_err(|_| Error::with("scan.mesh.invalid_parameter", "--rotation needs nine numbers".into()))?;
            let row = |k: usize| [t[3 * k], t[3 * k + 1], t[3 * k + 2]];
            let rigid =
                fid_geo_frame::Rigid::new([row(0), row(1), row(2)], three(a, "translation")?).map_err(|_| invalid())?;
            let half = three(a, "half_extents")?;
            Ok(CutBox::oriented(rigid.r(), rigid.t(), half.map(|h| 0. - h), half)?)
        }
        _ => Err(Error::with(
            "scan.mesh.invalid_parameter",
            "a box needs --min and --max, or --rotation, --translation and --half-extents".into(),
        )),
    }
}

pub(super) fn run(p: &Project, id: &str, a: &Args) -> Result<Pending> {
    if id == "mesh.merge_meshes" {
        let ids = a.ids("meshes")?;
        let mut unique = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        if unique.len() != ids.len() {
            return Err(Error::with("scan.mesh.invalid_parameter", "a mesh is given twice".into()));
        }
        let views = ids.iter().map(|&id| verified(p, id)).collect::<Result<Vec<_>>>()?;
        let weld = if a.has("weld_tolerance") { a.num("weld_tolerance")? } else { 0. };
        let (out, r) = merge(&views, weld)?;
        let report = obj([
            ("inputs", CValue::Arr(r.inputs.iter().map(|&(v, t)| counts(v, t)).collect())),
            ("welded_vertices", CValue::Num(r.welded as f64)),
            ("degenerate_triangles", CValue::Num(r.degenerate as f64)),
        ]);
        return Ok(Pending { report, ..made(ids, vec![out]) });
    }
    if id == "mesh.cut_curve" {
        let handle = a.id("mesh")?;
        let flat = a.numbers("polyline")?;
        let (points, rest) = flat.as_chunks::<3>();
        if !rest.is_empty() {
            return Err(Error::with(
                "scan.mesh.invalid_parameter",
                "--polyline needs three numbers for each corner".into(),
            ));
        }
        let curve = Curve::new(points, three(a, "direction")?)?;
        let side = match a.string("side")? {
            "inside" => Of::Inside,
            "outside" => Of::Outside,
            _ => Of::Both,
        };
        let (parts, layers) = cut_curve(verified(p, handle)?, &curve, side)?;
        let mut out = made(vec![handle], parts);
        if let CValue::Obj(report) = &mut out.report {
            report.insert("layers".to_string(), CValue::Num(layers as f64));
        }
        return Ok(out);
    }
    if id == "mesh.cut_selection" {
        let (handle, picked) = (a.id("mesh")?, a.id("selection")?);
        let input = verified(p, handle)?;
        let stale = "scan.mesh.stale_selection";
        let chosen = p.selection(a, "selection", handle, stale, Rows::Faces)?.ok_or_else(invalid)?;
        if chosen.len() as u64 != input.mesh().triangle_count() {
            return Err(Error::new(stale));
        }
        let keep = a.string("mode")? == "keep";
        let digest = Region::new(handle, input.digest(), input.mesh(), chosen.to_vec()).identity();
        let out = cut_out(input, chosen, CutOut::Cut { keep }, digest)?;
        let kept: Vec<bool> = chosen.iter().map(|c| *c == keep).collect();
        let rims = new_rims(input.mesh(), &kept)?;
        let rims = rims.iter().map(|r| {
            obj([("perimeter", CValue::Num(r.perimeter)), ("vertices", CValue::Num(r.vertices.len() as f64))])
        });
        let report = obj([
            ("loops", CValue::Arr(rims.collect())),
            ("mesh", counts(out.mesh().vertex_count(), out.mesh().triangle_count())),
        ]);
        return Ok(Pending { report, ..made(vec![handle, picked], vec![out]) });
    }
    let handle = a.id("mesh")?;
    let input = verified(p, handle)?;
    let outputs = if id == "mesh.clip_box" {
        vec![clip_box(input, &bounds(a)?)?]
    } else {
        let plane = CutPlane::new(three(a, "point")?, three(a, "normal")?)?;
        match a.string("side") {
            Ok("positive") => cut_plane(input, &plane, Side::Positive)?,
            Ok("negative") => cut_plane(input, &plane, Side::Negative)?,
            Ok(_) => cut_plane(input, &plane, Side::Both)?,
            Err(_) => vec![clip_halfspace(input, &plane)?],
        }
    };
    Ok(made(vec![handle], outputs))
}
