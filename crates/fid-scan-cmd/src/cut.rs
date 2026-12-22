//! Plane cuts, clips and merges of meshes (spec nodes `SCAN.MESHOP.CUT.PLANE` and `MERGE`).
//!
//! An oriented box is `--transform` with twelve numbers, the three rows of the rotation and then the
//! translation in metres, and `--half-extents`; its centre is the origin of that transform.
use super::*;
use fid_scan_mesh::{
    cut::{
        merge::merge,
        plane::{clip_box, clip_halfspace, cut_plane, CutBox, CutPlane, Side},
    },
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
            ("transform?", "numbers"),
            ("half_extents?", "numbers"),
        ],
    },
    Spec {
        id: "mesh.merge_meshes",
        title: "Merge meshes and weld their boundaries",
        fields: &[("meshes", "ids"), ("weld_tolerance?", "number")],
    },
];

fn invalid() -> Error {
    Error::new("scan.mesh.invalid_parameter")
}
fn three(a: &Args, key: &str) -> Result<[f64; 3]> {
    a.numbers(key).map_err(|_| invalid())?.try_into().map_err(|_| invalid())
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
    Pending { inputs, outputs, report: obj([("meshes", CValue::Arr(rows))]) }
}

fn bounds(a: &Args) -> Result<CutBox> {
    let given = ["min", "max", "transform", "half_extents"].map(|k| a.has(k));
    match given {
        [true, true, false, false] => Ok(CutBox::aligned(three(a, "min")?, three(a, "max")?)?),
        [false, false, true, true] => {
            let t: [f64; 12] = a.numbers("transform")?.try_into().map_err(|_| invalid())?;
            let row = |k: usize| [t[3 * k], t[3 * k + 1], t[3 * k + 2]];
            let rigid = fid_geo_frame::Rigid::new([row(0), row(1), row(2)], row(3)).map_err(|_| invalid())?;
            let half = three(a, "half_extents")?;
            Ok(CutBox::oriented(rigid.r(), rigid.t(), half.map(|h| 0. - h), half)?)
        }
        _ => Err(invalid()),
    }
}

pub(super) fn run(p: &Project, id: &str, a: &Args) -> Result<Pending> {
    if id == "mesh.merge_meshes" {
        let ids = a.ids("meshes")?;
        let mut unique = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        if unique.len() != ids.len() {
            return Err(invalid());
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
