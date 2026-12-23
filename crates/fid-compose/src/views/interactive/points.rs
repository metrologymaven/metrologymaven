//! Resolve project-authored points and imported meshes directly from the stage selected in
//! this viewport's revision. They need not have been used in a scan job: what a person has just
//! imported is there to be seen.
use super::*;
use fid_geo_cmd::{
    given::{points_of, POINT_SET_TYPE},
    valued,
};
use fid_geo_types::{FrameRef, Mesh, PointSet};

fn field<'a>(v: &'a CValue, key: &str) -> Result<&'a CValue, BusError> {
    let CValue::Obj(o) = v else { return Err(invalid("InvalidGeometry")) };
    o.get(key).ok_or_else(|| invalid("InvalidGeometry"))
}
fn id(v: &CValue, key: &str) -> Result<Uuid, BusError> {
    let CValue::Str(s) = field(v, key)? else { return Err(invalid("InvalidGeometry")) };
    Uuid::parse(s).map_err(|_| invalid("InvalidGeometry"))
}

/// The imported meshes of the last revision that was read, by digest: a view is drawn again far more
/// often than a file is imported.
#[derive(Default)]
pub(super) struct Imported(Mutex<BTreeMap<Digest, Mesh>>);

impl Imported {
    fn known(&self, digest: &Digest) -> Option<Mesh> {
        self.0.lock().ok()?.get(digest).cloned()
    }
}

pub(super) fn read(
    state: &dyn StateView,
    namespace: Uuid,
    ctx: &HandlerCtx,
    elements: &mut BTreeMap<Uuid, GeometryElement>,
) -> Result<(), HandlerError> {
    each(state, namespace, ctx, POINT_SET_TYPE, elements, |_, _, value, _| {
        let frame = FrameRef::from_bytes(*id(value, "frame")?.as_bytes());
        let points = points_of(value).map_err(|_| invalid("InvalidGeometry"))?;
        let set = PointSet::from_points(frame, &points).map_err(|_| invalid("InvalidGeometry"))?;
        Ok(Some(GeometryElement::PointSet(set)))
    })
}

/// Puts in the meshes that an import brought in and that no scan command has read yet.
pub(super) fn read_imported(
    state: &dyn StateView,
    namespace: Uuid,
    ctx: &HandlerCtx,
    elements: &mut BTreeMap<Uuid, GeometryElement>,
    imported: &Imported,
    assets: Option<&crate::assets::Assets>,
) -> Result<(), HandlerError> {
    let mut used = BTreeMap::new();
    each(state, namespace, ctx, crate::scan_mesh::MESH_TYPE, elements, |element, digest, value, there| {
        if let Some(there) = there {
            return Ok(Some(there));
        }
        // One that has no shape, as after a flat placement, leaves the others in view.
        if !matches!(value, CValue::Str(_)) {
            // It is in the project store, whose reader keeps what it has read.
            let found = assets.and_then(|a| a.meshes(state, Some(element), digest.as_str(), value).ok()?.pop());
            return Ok(found.map(|mesh| GeometryElement::Mesh(Mesh::clone(&mesh))));
        }
        let mesh = imported.known(&digest).or_else(|| crate::scan_mesh::decode(value).ok());
        Ok(mesh.map(|mesh| {
            used.insert(digest, mesh.clone());
            GeometryElement::Mesh(mesh)
        }))
    })?;
    if let Ok(mut all) = imported.0.lock() {
        *all = used;
    }
    Ok(())
}

/// Every element of a type that is shown and up to date, by its stored value and what is known of it
/// already. The others are taken out.
fn each(
    state: &dyn StateView,
    namespace: Uuid,
    ctx: &HandlerCtx,
    kind: &str,
    elements: &mut BTreeMap<Uuid, GeometryElement>,
    mut make: impl FnMut(&Uuid, Digest, &CValue, Option<GeometryElement>) -> Result<Option<GeometryElement>, BusError>,
) -> Result<(), HandlerError> {
    let mut params = CValue::Obj(BTreeMap::from([("type".into(), CValue::Str(kind.into()))]));
    loop {
        let page = fid_project_cmd::query::list_result(state, &params, namespace)?;
        let CValue::Arr(rows) = field(&page, "elements")? else { return Err(invalid("InvalidGeometry").into()) };
        for row in rows {
            if ctx.cancel().is_cancelled() {
                return Err(HandlerError::Cancelled);
            }
            let entity = id(row, "id")?;
            let there = elements.remove(&entity);
            if !matches!(field(row, "visible")?, CValue::Bool(true))
                || !matches!(field(row,"state")?, CValue::Str(s) if s=="current")
            {
                continue;
            }
            let (digest, value) = valued::current_value(state, &entity, kind, &id(row, "stage")?)?;
            if let Some(element) = make(&entity, digest, value, there)? {
                elements.insert(entity, element);
            }
        }
        let next = field(&page, "next")?;
        if *next == CValue::Null {
            return Ok(());
        }
        if let CValue::Obj(o) = &mut params {
            o.insert("page_token".into(), next.clone());
        }
    }
}
