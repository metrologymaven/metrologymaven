//! Committed project state that the scan commands take as input: the meshes that
//! `import.mesh_3mf@1` brought in, and the pose of an alignment. Both are read at the head of the
//! call. What a call used is recorded with it, so replay reads the same values and never the
//! latest ones.
use crate::interop::imports;
use fid_bus::{
    error::{BusError, Detail, PreconditionReason, ValidationReason},
    handler::{EntityId, StateView},
};
use fid_canon::CValue as V;
use fid_geo_cmd::valued;
use fid_geo_frame::Rigid;
use fid_geo_types::Mesh;
use fid_io_mesh::tmf;
use fid_io_reg::{Budget, Principal};
use fid_project::{StageListing, Uuid};
use fid_project_cmd::BusView;
use fid_store::Store;
use fid_types::Digest;

pub(crate) const MESH_TYPE: &str = "geo.mesh";
/// Kind of a value that an import brought in.
pub(crate) const VALUE_KIND: &str = "ImportedValue";

fn bad(reason: &str) -> BusError {
    BusError::Validation(ValidationReason::Schema, Detail::new(reason))
}
fn missing(reason: &str) -> BusError {
    BusError::Precondition(PreconditionReason::False, Detail::new(reason))
}

pub(crate) fn active_stage(view: &dyn StateView, namespace: Uuid) -> Result<Uuid, BusError> {
    Ok(StageListing::read(&BusView(view), namespace).map_err(|e| fid_project_cmd::tree::to_bus_error(&e))?.active_stage)
}

/// The mesh of an imported value, placed by the build transforms of its file. The project's
/// geometry is in metres in the frame of the file.
pub(crate) fn decode(store: &Store, body: &V) -> Result<Mesh, BusError> {
    let bytes = imports::mesh_blob(store, body)?;
    let mut budget = Budget::new(Principal::Script, &Default::default()).map_err(|e| bad(e.code()))?;
    let item = tmf::decode_item(&bytes, &mut budget).map_err(|e| bad(e.code))?;
    let mesh = &item.geometry.mesh;
    if item.frames.iter().all(|f| *f == tmf::IDENTITY) {
        return Ok(mesh.clone());
    }
    let mut points =
        (0..mesh.vertex_count()).map(|i| mesh.vertex(i)).collect::<Option<Vec<_>>>().ok_or_else(|| bad("mesh"))?;
    // A mirrored placement turns the surface inside out, so its triangles go round the other way.
    let mut inside_out = false;
    // Outward to inward, row vectors: the innermost frame applies first.
    for f in item.frames.iter().rev() {
        let det = f[0] * (f[4] * f[8] - f[5] * f[7]) - f[1] * (f[3] * f[8] - f[5] * f[6])
            + f[2] * (f[3] * f[7] - f[4] * f[6]);
        if det.is_nan() || det == 0. {
            return Err(missing("a flat 3MF placement has no outside"));
        }
        inside_out ^= det < 0.;
        for p in &mut points {
            let [x, y, z] = *p;
            *p = std::array::from_fn(|k| x * f[k] + y * f[3 + k] + z * f[6 + k] + f[9 + k]);
        }
    }
    let triangles: Vec<_> = mesh.triangles().map(|[a, b, c]| if inside_out { [a, c, b] } else { [a, b, c] }).collect();
    Mesh::from_points(mesh.frame(), &points, &triangles).map_err(|_| bad("mesh"))
}

/// The value with this digest.
pub(crate) fn stored(store: &Store, view: &dyn StateView, key: &str) -> Result<Mesh, BusError> {
    let value = view.entity(&EntityId::new(key)?).filter(|e| e.kind == VALUE_KIND);
    decode(store, value.ok_or_else(|| missing("imported mesh unavailable"))?.body)
}

/// The digest an imported mesh has in the active stage; `None` for any other element.
pub(crate) fn current(view: &dyn StateView, namespace: Uuid, id: &Uuid) -> Result<Option<Digest>, BusError> {
    if view.entity(&EntityId::new(&id.to_string())?).is_none_or(|e| e.kind != MESH_TYPE) {
        return Ok(None);
    }
    let stage = active_stage(view, namespace)?;
    Ok(Some(valued::current_value(view, id, MESH_TYPE, &stage)?.0))
}

/// Rotation rows, then the translation. Negative zero is written as zero, as canonical JSON does.
pub(crate) fn pose_value(pose: &Rigid) -> V {
    V::Arr(pose.r().into_iter().flatten().chain(pose.t()).map(|x| V::Num(x + 0.)).collect())
}
pub(crate) fn pose_of(v: &V) -> Option<Rigid> {
    let V::Arr(list) = v else { return None };
    let n = list.iter().map(|x| if let V::Num(x) = x { Some(*x) } else { None }).collect::<Option<Vec<_>>>()?;
    let [a, b, c, d, e, f, g, h, i, x, y, z] = n.try_into().ok()?;
    Rigid::new([[a, b, c], [d, e, f], [g, h, i]], [x, y, z]).ok()
}
