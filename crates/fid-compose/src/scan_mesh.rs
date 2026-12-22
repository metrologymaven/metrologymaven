//! Committed project state that the scan and alignment commands take as input: the meshes that
//! `import.mesh_3mf@1` brought in, and the pose of an alignment. Both are read at the head of the
//! call. What a call used is recorded with it, so replay reads the same values and never the
//! latest ones.
use crate::{inspection, interop::imports};
use fid_align::{
    compose_to_root,
    rps_run::{Sources, Surface},
    workspace::Workspace,
};
use fid_bus::{
    error::{BusError, Detail, PreconditionReason, ValidationReason},
    handler::{EntityId, StateView},
};
use fid_canon::CValue as V;
use fid_dep::{EdgesSet, ElementState};
use fid_geo_cmd::valued;
use fid_geo_frame::{Rigid, Transform};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::Mesh;
use fid_io_mesh::tmf;
use fid_io_reg::{Budget, Principal};
use fid_project::{StageListing, Uuid};
use fid_project_cmd::BusView;
use fid_types::Digest;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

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
pub(crate) fn decode(body: &V) -> Result<Mesh, BusError> {
    let bytes = imports::mesh_blob(body)?;
    let mut budget = Budget::new(Principal::Script, &Default::default()).map_err(|e| bad(e.code()))?;
    let item = tmf::decode_item(&bytes, &mut budget).map_err(|e| bad(e.code))?;
    let mesh = &item.geometry.mesh;
    if item.frames.iter().all(|f| *f == tmf::IDENTITY) {
        return Ok(mesh.clone());
    }
    let mut points =
        (0..mesh.vertex_count()).map(|i| mesh.vertex(i)).collect::<Option<Vec<_>>>().ok_or_else(|| bad("mesh"))?;
    // Outward to inward, row vectors: the innermost frame applies first.
    for f in item.frames.iter().rev() {
        let det = f[0] * (f[4] * f[8] - f[5] * f[7]) - f[1] * (f[3] * f[8] - f[5] * f[6])
            + f[2] * (f[3] * f[7] - f[4] * f[6]);
        if det.is_nan() || det <= 0. {
            return Err(missing("a mirrored or flat 3MF placement has no outside"));
        }
        for p in &mut points {
            let [x, y, z] = *p;
            *p = std::array::from_fn(|k| x * f[k] + y * f[3 + k] + z * f[6 + k] + f[9 + k]);
        }
    }
    let triangles: Vec<_> = mesh.triangles().collect();
    Mesh::from_points(mesh.frame(), &points, &triangles).map_err(|_| bad("mesh"))
}

/// The value with this digest.
pub(crate) fn stored(view: &dyn StateView, key: &str) -> Result<Mesh, BusError> {
    let value = view.entity(&EntityId::new(key)?).filter(|e| e.kind == VALUE_KIND);
    decode(value.ok_or_else(|| missing("imported mesh unavailable"))?.body)
}

/// The digest an imported mesh has in the active stage; `None` for any other element.
pub(crate) fn current(view: &dyn StateView, namespace: Uuid, id: &Uuid) -> Result<Option<Digest>, BusError> {
    if view.entity(&EntityId::new(&id.to_string())?).is_none_or(|e| e.kind != MESH_TYPE) {
        return Ok(None);
    }
    let stage = active_stage(view, namespace)?;
    Ok(Some(valued::current_value(view, id, MESH_TYPE, &stage)?.0))
}

fn surface(view: &dyn StateView, digest: Digest) -> Result<Arc<Surface>, BusError> {
    let mesh = stored(view, digest.as_str())?;
    let ids: Vec<_> = (0..mesh.triangle_count()).collect();
    let bvh = PrimitiveBvh::build(&mesh, &ids, 1).map_err(|_| bad("mesh"))?;
    let frame = mesh.frame();
    Ok(Arc::new(Surface { digest, mesh, bvh, frame }))
}

fn field<'a>(v: &'a V, key: &str) -> Option<&'a V> {
    if let V::Obj(o) = v {
        o.get(key)
    } else {
        None
    }
}
fn uuid(v: &V) -> Option<Uuid> {
    if let V::Str(s) = v {
        Uuid::parse(s).ok()
    } else {
        None
    }
}
fn with(base: &Sources, found: BTreeMap<Uuid, Arc<Surface>>) -> Sources {
    let mut out = base.clone();
    // A host's own surfaces win: they are what it opened the project with.
    let map = out.surfaces.get_or_insert_with(BTreeMap::new);
    for (id, s) in found {
        map.entry(id).or_insert(s);
    }
    out
}

/// The sources of a new alignment call: every imported mesh its points name, as it is now.
pub(crate) fn sources(view: &dyn StateView, namespace: Uuid, base: &Sources, params: &V) -> Result<Sources, BusError> {
    let mut found = BTreeMap::new();
    if let Some(V::Arr(points)) = field(params, "points") {
        for p in points {
            let mesh = field(p, "source").and_then(|s| field(s, "Surface")).and_then(|s| field(s, "mesh"));
            let Some(id) = mesh.and_then(uuid) else { continue };
            if found.contains_key(&id) {
                continue;
            }
            if let Some(digest) = current(view, namespace, &id)? {
                found.insert(id, surface(view, digest)?);
            }
        }
    }
    Ok(with(base, found))
}

/// The sources of a committed alignment: the versions its record names.
pub(crate) fn recorded(view: &dyn StateView, base: &Sources, entry: &V) -> Result<Sources, BusError> {
    let mut found = BTreeMap::new();
    if let Some(V::Arr(inputs)) = field(entry, "result").and_then(|r| field(r, "inputs")) {
        for input in inputs {
            let (Some(id), Some(V::Str(key))) = (field(input, "id").and_then(uuid), field(input, "digest")) else {
                continue;
            };
            let imported = view.entity(&EntityId::new(key)?).is_some_and(|e| e.kind == VALUE_KIND);
            if imported {
                let digest = Digest::parse(key).map_err(|_| bad("alignment input"))?;
                found.insert(id, surface(view, digest)?);
            }
        }
    }
    Ok(with(base, found))
}

/// Makes the surfaces known to the dependency graph of `workspace`: an alignment may only depend
/// on elements that are in it.
pub(crate) fn enter(workspace: &mut Workspace, sources: &Sources) -> Result<(), BusError> {
    for id in sources.surfaces.iter().flat_map(BTreeMap::keys) {
        if !workspace.edges.contains(id) {
            let alone = EdgesSet::from_set(*id, &BTreeSet::new()).map_err(|_| bad("alignment input"))?;
            workspace.edges.apply(&[alone]).map_err(|_| bad("alignment input"))?;
            workspace.states.insert(*id, ElementState::Current);
        }
    }
    Ok(())
}

/// The pose of a committed alignment or of a frame that `align.create_frame@1` made, from the
/// measured frame to the root. `None` when there is neither.
pub(crate) fn pose(view: &dyn StateView, inputs: &inspection::Inputs, id: Uuid) -> Result<Option<Rigid>, BusError> {
    let workspace = inspection::committed_alignments(view, inputs)?;
    let placed = if let Some(alignment) = workspace.model.get(&id) {
        if alignment.status() != fid_align::AlignmentStatus::Ok {
            return Err(missing("the alignment is outdated or did not converge"));
        }
        compose_to_root(&workspace.model, id).map_err(|e| bad(e.code()))?
    } else if let Some(named) = workspace.frame(id) {
        let tree = workspace.tree().map_err(|e| bad(&e.code))?;
        tree.resolve(named.frame.id, tree.world()).map_err(|_| bad("frame"))?
    } else {
        return Ok(None);
    };
    match placed {
        Transform::Rigid(pose) => Ok(Some(pose)),
        _ => Err(missing("the alignment is not rigid")),
    }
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
