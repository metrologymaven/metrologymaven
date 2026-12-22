//! Imported scans as the measured side of an alignment, and an alignment of the project as the
//! pose of a comparison.
use super::*;
use crate::assets::{self, Assets};
use fid_align::rps_run::Sources;
use fid_bus::handler::CancelToken;
use fid_geo_frame::{Rigid, Transform};
use fid_project::StageListing;
use fid_project_cmd::BusView;

/// The meshes that the points of `params` are measured on.
fn measured_on(params: &V) -> Vec<Uuid> {
    let Ok(V::Arr(points)) = field(params, "points") else { return Vec::new() };
    let mesh = |point| text(field(field(point, "source").ok()?, "Surface").ok()?, "mesh");
    points.iter().filter_map(mesh).filter_map(|id| Uuid::parse(id).ok()).collect()
}

/// The host's measurements and the imported meshes, with their IDs, that the alignments of the project, or the call
/// (the project namespace and the parameters), measure on. A new call reads the active stage.
fn sources(
    host: &Inputs,
    assets: Option<&Assets>,
    view: &dyn StateView,
    call: Option<(Uuid, &V)>,
    cancel: &CancelToken,
) -> Result<(Sources, Vec<Uuid>), BusError> {
    let mut all = host.measurements.clone();
    let Some(assets) = assets else { return Ok((all, Vec::new())) };
    let mut wanted = Vec::new();
    for entry in history(view, "alignment") {
        wanted.extend(measured_on(field(entry?, "params")?).into_iter().map(|id| (id, None)));
    }
    if let Some((namespace, new)) = call.map(|(n, p)| (n, measured_on(p))).filter(|(_, new)| !new.is_empty()) {
        let listing = StageListing::read(&BusView(view), namespace);
        let stage = listing.map_err(|e| fid_project_cmd::tree::to_bus_error(&e))?.active_stage;
        wanted.extend(new.into_iter().map(|id| (id, Some(stage))));
    }
    if wanted.is_empty() {
        return Ok((all, Vec::new()));
    }
    let surfaces = all.surfaces.get_or_insert_with(BTreeMap::new);
    let mut measured = Vec::new();
    for (id, stage) in wanted {
        // A new alignment is on what the active stage holds, also when an earlier one used the scan.
        let Some(found) = assets::reference(view, &id, stage.as_ref())? else { continue };
        if surfaces.contains_key(&id) {
            continue;
        }
        surfaces.insert(id, assets.surface(view, &found, cancel)?);
        measured.push(id);
    }
    Ok((all, measured))
}

/// The alignments of the project at `view`, and what they and a call are measured on.
pub(super) fn workspace(
    host: &Inputs,
    assets: Option<&Assets>,
    view: &dyn StateView,
    call: Option<(Uuid, &V)>,
    cancel: &CancelToken,
) -> Result<(workspace::Workspace, Sources), BusError> {
    let (sources, measured) = sources(host, assets, view, call, cancel)?;
    let mut ws = host.alignments.clone();
    for id in measured {
        ws.add_source(id).map_err(|e| bad(&e.code))?;
    }
    for entry in history(view, "alignment") {
        let data = entry?;
        let bytes = to_canonical_bytes(data).map_err(invalid)?;
        if matches!(text(data, "command"), Some(ITERATIVE | VECTOR)) {
            ws.replay_rps(&bytes, &sources)
        } else {
            ws.replay(&bytes)
        }
        .map_err(|e| bad(&e.code))?;
    }
    Ok((ws, sources))
}

/// The pose of alignment `id` from its measured coordinates to the world, or `None` when the
/// project has no such alignment.
pub(crate) fn alignment_pose(
    host: &Inputs,
    assets: &Assets,
    view: &dyn StateView,
    id: &Uuid,
    cancel: &CancelToken,
) -> Result<Option<Rigid>, BusError> {
    let (ws, _) = workspace(host, Some(assets), view, None, cancel)?;
    if ws.model.get(id).is_none() {
        return Ok(None);
    }
    match fid_align::compose_to_root(&ws.model, *id).map_err(|e| bad(e.code()))? {
        Transform::Rigid(pose) => Ok(Some(pose)),
        _ => Err(bad("a comparison needs an alignment without a scale")),
    }
}
