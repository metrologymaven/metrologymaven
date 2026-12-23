//! Where `construct.sample_surface_points@1` and `construct.extract_edge@1` find their geometry: in the
//! typed geometry of the open project (`GEO.TYPES.REG`: CAD bodies and meshes that the host loads), or
//! in a mesh that was imported into the project (`IO.MESH.TMF`).
use crate::{
    assets::Assets,
    interop::{bad, imports},
    ProjectParts,
};
use fid_bus::{
    error::{BusError, Detail, NotFoundReason},
    handler::{EntityId, HandlerSet, StateView},
};
use fid_canon::CValue;
use fid_construct_cmd::nominal::{Found, NominalSource, Shape};
use fid_geo_cmd::{cad_topo::load_body, geometry::bus::GeometryHost, valued, TreeEntry};
use fid_geo_types::{digest::digest_mesh, FrameRef, GeometryElement, Mesh};
use fid_io_mesh::tmf;
use fid_io_reg::{Budget, Principal};
use fid_project::Uuid;
use std::sync::Arc;

pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    let assets = parts.scan.as_ref().map(|scan| scan.assets());
    let host: Arc<dyn NominalSource> = Arc::new(Host(Arc::clone(&parts.geometry), assets));
    fid_construct_cmd::nominal::register(set, parts.namespace, &parts.ids, &host)
}

struct Host(Arc<dyn GeometryHost>, Option<Arc<Assets>>);

impl NominalSource for Host {
    fn nominal(&self, view: &dyn StateView, element: &Uuid, stage: &Uuid) -> Result<Found, BusError> {
        let state = self.0.snapshot(view)?;
        if let Some(TreeEntry::Geometry(entry)) = state.tree.get(element) {
            let frame = |f: FrameRef| Some(Uuid::from_bytes(f.to_bytes()));
            return match &entry.element {
                GeometryElement::CadBody(_) => {
                    let (reference, body) = load_body(&state.tree, state.source.as_ref(), *element)
                        .map_err(|e| bad(format!("{element}: {}", e.code())))?;
                    let digest = reference.source_digest();
                    Ok(Found { digest, frame: frame(reference.frame()), shape: Shape::Body(Arc::new(body)) })
                }
                GeometryElement::Mesh(mesh) => Ok(Found {
                    digest: digest_mesh(mesh).to_digest(),
                    frame: frame(mesh.frame()),
                    shape: Shape::Mesh(Arc::new(mesh.clone())),
                }),
                _ => Err(bad(format!("{element} is a set of points, and has no surface"))),
            };
        }
        match view.entity(&EntityId::new(&element.to_string())?).map(|e| e.kind) {
            Some("geo.mesh") => {
                let (digest, value) = valued::current_value(view, element, "geo.mesh", stage)?;
                let mesh = match value {
                    // An earlier version kept it in the event of the import.
                    CValue::Str(_) => Some(Arc::new(placed(&imports::mesh_blob(value)?)?)),
                    _ => {
                        let assets = self.1.as_ref().ok_or_else(|| bad("this project has no store for geometry"))?;
                        assets.meshes(view, Some(element), digest.as_str(), value)?.pop()
                    }
                };
                let mesh = mesh.ok_or_else(|| bad(format!("{element} has no mesh")))?;
                Ok(Found { digest, frame: None, shape: Shape::Mesh(mesh) })
            }
            Some(_) => Err(bad(format!("{element} is neither a CAD body nor a mesh"))),
            None => {
                let m = format!("{element} is not an element of this project");
                Err(BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new(&m)))
            }
        }
    }
}

/// The mesh of an imported item where its transforms put it. A transform that mirrors turns the
/// triangles round, so that their outside stays outside.
fn placed(bytes: &[u8]) -> Result<Mesh, BusError> {
    let refused = |e: tmf::Error| bad(e.code);
    // The import was within the limits of its caller; this only reads it back.
    let mut budget = Budget::new(Principal::Human, &Default::default()).map_err(bad)?;
    let item = tmf::decode_item(bytes, &mut budget).map_err(refused)?;
    let mesh = &item.geometry.mesh;
    if item.frames.iter().all(|f| *f == tmf::IDENTITY) {
        return Ok(mesh.clone());
    }
    // Rows of a 3MF transform: three for the axes, one for the origin. The innermost comes first.
    let mut points: Vec<[f64; 3]> = (0..mesh.vertex_count()).filter_map(|i| mesh.vertex(i)).collect();
    let mut mirrored = false;
    for m in item.frames.iter().rev() {
        for p in &mut points {
            *p = [0, 1, 2].map(|k| ((p[0] * m[k] + p[1] * m[3 + k]) + p[2] * m[6 + k]) + m[9 + k]);
        }
        let minor = |a: usize, b: usize| m[a] * m[b];
        let det = (m[0] * (minor(4, 8) - minor(5, 7)) - m[1] * (minor(3, 8) - minor(5, 6)))
            + m[2] * (minor(3, 7) - minor(4, 6));
        if det == 0.0 || !det.is_finite() {
            return Err(bad("the mesh is placed with a transform that flattens it"));
        }
        mirrored ^= det < 0.0;
    }
    let triangles: Vec<[u64; 3]> =
        mesh.triangles().map(|[a, b, c]| if mirrored { [a, c, b] } else { [a, b, c] }).collect();
    Mesh::from_points(mesh.frame(), &points, &triangles).map_err(bad)
}
