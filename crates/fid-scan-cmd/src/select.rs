//! Mesh selections made from geometry, delete and isolate (spec node `SCAN.MESHOP.SEL`).
//!
//! A selection is an element of the project like any other: it names its mesh and the digest that
//! mesh had, so a command given it on another version refuses it. Commands that work on vertices or on
//! the points of a field take from it the vertices whose triangles are all selected.
use super::*;
use fid_geo_dist::{FaceSetTarget, MeshProjection, MeshQuery, MeshTarget, ProjectionOptions};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::Mesh;
use fid_scan_mesh::{select, MeshOpError};

pub const SPECS: &[Spec] = &[
    Spec {
        id: "mesh.select_patch",
        title: "Select the smooth patch around a triangle",
        fields: &[("mesh", "id"), ("seed_triangle", "integer"), ("max_dihedral", "number")],
    },
    Spec {
        id: "mesh.select_curvature",
        title: "Select triangles by mean curvature in 1/m",
        fields: &[("mesh", "id"), ("min", "string"), ("max", "string")],
    },
    Spec {
        id: "mesh.select_on_surface",
        title: "Select triangles near a reference surface",
        fields: &[("mesh", "id"), ("reference", "id"), ("distance", "number"), ("faces?", "id")],
    },
    Spec {
        id: "mesh.select_visible",
        title: "Keep the selected triangles a camera sees",
        fields: &[
            ("mesh", "id"),
            ("selection", "id"),
            ("projection", "perspective|orthographic"),
            ("eye?", "numbers"),
            ("direction?", "numbers"),
        ],
    },
    Spec {
        id: "mesh.delete_selection",
        title: "Delete the selected triangles",
        fields: &[("mesh", "id"), ("selection", "id")],
    },
    Spec {
        id: "mesh.isolate_selection",
        title: "Keep only the selected triangles",
        fields: &[("mesh", "id"), ("selection", "id")],
    },
];
const STALE: &str = "geo.selection.stale";

/// What a selection is used on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rows {
    /// Triangles or CAD faces.
    Faces,
    /// Mesh vertices or cloud points.
    Points,
}

/// A selection made by a command: triangles of one version of a mesh.
#[derive(Debug, Clone, PartialEq)]
pub struct Region {
    pub target: Uuid,
    /// The digest the mesh had.
    pub digest: Digest,
    pub triangles: Vec<bool>,
    /// The vertices whose triangles are all selected.
    pub vertices: Vec<bool>,
}

impl Region {
    pub(crate) fn new(target: Uuid, digest: Digest, mesh: &Mesh, triangles: Vec<bool>) -> Region {
        let mut vertices = vec![false; mesh.vertex_count() as usize];
        for chosen in [true, false] {
            for (t, _) in mesh.triangles().zip(&triangles).filter(|(_, c)| **c == chosen) {
                for v in t {
                    vertices[v as usize] = chosen;
                }
            }
        }
        Region { target, digest, triangles, vertices }
    }
    /// The digest of the selection itself.
    pub fn identity(&self) -> Digest {
        let mut bytes = b"fid.scan.region@1".to_vec();
        bytes.extend(self.target.as_bytes());
        bytes.extend(self.digest.to_bytes());
        bytes.extend(self.triangles.iter().copied().map(u8::from));
        Digest::from_bytes(digest_bytes(&bytes).0)
    }
}

impl Project {
    /// The target of a selection, the digest the target had and the flags for `rows`.
    pub fn chosen(&self, key: Uuid, rows: Rows) -> Option<(Uuid, Digest, &[bool])> {
        if let Some(s) = self.selections.get(&key) {
            return Some((s.target, s.digest, &s.mask));
        }
        let Some(Element::Region(r)) = self.elements.get(&key) else { return None };
        Some((r.target, r.digest, if rows == Rows::Faces { &r.triangles } else { &r.vertices }))
    }
}

fn invalid() -> Error {
    Error::new("scan.mesh.invalid_parameter")
}
fn three(a: &Args, key: &str) -> Result<[f64; 3]> {
    a.numbers(key)?.try_into().map_err(|_| {
        Error::with("scan.mesh.invalid_parameter", format!("--{} needs three numbers", key.replace('_', "-")))
    })
}

pub(super) fn run(p: &Project, id: &str, a: &Args) -> Result<Pending> {
    let handle = a.id("mesh")?;
    let view = p.mesh(handle)?;
    let mesh = view.mesh();
    let mut inputs = vec![handle];
    let picked = if a.has("selection") {
        inputs.push(a.id("selection")?);
        Some(p.selection(a, "selection", handle, STALE, Rows::Faces)?.ok_or_else(invalid)?)
    } else {
        None
    };
    let triangles = match (id, picked) {
        ("mesh.select_patch", _) => select::patch(mesh, a.int("seed_triangle")?, a.num("max_dihedral")?)?,
        ("mesh.select_curvature", _) => {
            let limit = |key: &str| a.string(key)?.parse::<f64>().map_err(|_| invalid());
            select::curvature(mesh, limit("min")?, limit("max")?)?
        }
        ("mesh.select_on_surface", _) => {
            let reference = a.id("reference")?;
            inputs.push(reference);
            if a.has("faces") {
                inputs.push(a.id("faces")?);
            }
            on_surface(p, a, mesh, reference)?
        }
        ("mesh.select_visible", Some(chosen)) => {
            let camera = match (a.string("projection")?, a.has("eye"), a.has("direction")) {
                ("perspective", true, false) => select::Camera::Perspective { eye: three(a, "eye")? },
                ("orthographic", false, true) => select::Camera::Orthographic { direction: three(a, "direction")? },
                _ => {
                    return Err(Error::with(
                        "scan.mesh.invalid_parameter",
                        "--projection perspective needs --eye, orthographic needs --direction".into(),
                    ))
                }
            };
            select::visible(mesh, chosen, &camera)?
        }
        (_, Some(chosen)) => {
            let digest = Region::new(handle, view.digest(), mesh, chosen.to_vec()).identity();
            let input = view.verified(&view.digest())?;
            let op = if id == "mesh.delete_selection" { select::CutOut::Delete } else { select::CutOut::Isolate };
            let out = select::cut_out(input, chosen, op, digest)?;
            let report = obj([("triangles", CValue::Num(out.mesh().triangle_count() as f64))]);
            return Ok(Pending { inputs, outputs: vec![Element::DerivedMesh(Box::new(out))], report, effect: None });
        }
        _ => return Err(invalid()),
    };
    let region = Region::new(handle, view.digest(), mesh, triangles);
    let count = |v: &[bool]| CValue::Num(v.iter().filter(|c| **c).count() as f64);
    let report = obj([("triangles", count(&region.triangles)), ("vertices", count(&region.vertices))]);
    Ok(Pending { inputs, outputs: vec![Element::Region(Box::new(region))], report, effect: None })
}

fn on_surface(p: &Project, a: &Args, mesh: &Mesh, reference: Uuid) -> Result<Vec<bool>> {
    let distance = a.num("distance")?;
    if distance < 0. {
        return Err(Error::with("scan.mesh.invalid_parameter", "--distance is below 0".into()));
    }
    let faces = p.selection(a, "faces", reference, STALE, Rows::Faces)?;
    let failed = |code| MeshOpError::Op { code };
    let options = ProjectionOptions { max_distance: Some(distance), ..Default::default() };
    match p.elements.get(&reference) {
        Some(Element::Cad { body, frame }) => {
            if *frame != mesh.frame() {
                return Err(Error::new("geo.frame.mismatch"));
            }
            let target = compare::face_set(body, *frame, faces).map_err(|_| invalid())?;
            let foot = |q: [f64; 3]| {
                let hit = FaceSetTarget::closest(&target, q, &options).map_err(|e| failed(e.code()))?;
                Ok(hit.map(|(_, h)| h.distance))
            };
            Ok(select::near(mesh, distance, &foot)?)
        }
        _ => {
            let other = p.mesh(reference)?;
            if other.mesh().frame() != mesh.frame() {
                return Err(Error::new("geo.frame.mismatch"));
            }
            let ids: Vec<u64> = (0..other.mesh().triangle_count()).collect();
            let bvh = PrimitiveBvh::build(other.mesh(), &ids, 1).map_err(|e| Error::new(e.code()))?;
            let target = MeshTarget::new(other.mesh(), &bvh).map_err(|e| Error::new(e.code()))?;
            let picked: Vec<u64> = match faces {
                Some(f) => ids.iter().copied().filter(|&i| f.get(i as usize) == Some(&true)).collect(),
                None => ids,
            };
            let subset = fid_geo_dist::TriangleSubset::new(&picked, other.mesh().triangle_count())
                .map_err(|e| Error::new(e.code()))?;
            let query = MeshQuery { max_distance: Some(distance), subset: Some(&subset) };
            let foot = |q: [f64; 3]| match target.closest(q, &query).map_err(|e| failed(e.code()))? {
                MeshProjection::Hit(h) => Ok(Some(h.dist)),
                MeshProjection::NoHit => Ok(None),
            };
            Ok(select::near(mesh, distance, &foot)?)
        }
    }
}
