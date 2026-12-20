//! Resolve project-authored points directly from the stage selected in
//! this viewport's revision. They need not have been used in a scan job.
use super::*;
use fid_geo_cmd::{
    given::{points_of, POINT_SET_TYPE},
    valued,
};
use fid_geo_types::{FrameRef, PointSet};

fn field<'a>(v: &'a CValue, key: &str) -> Result<&'a CValue, BusError> {
    let CValue::Obj(o) = v else { return Err(invalid("InvalidGeometry")) };
    o.get(key).ok_or_else(|| invalid("InvalidGeometry"))
}
fn id(v: &CValue, key: &str) -> Result<Uuid, BusError> {
    let CValue::Str(s) = field(v, key)? else { return Err(invalid("InvalidGeometry")) };
    Uuid::parse(s).map_err(|_| invalid("InvalidGeometry"))
}

pub(super) fn read(
    state: &dyn StateView,
    namespace: Uuid,
    ctx: &HandlerCtx,
    elements: &mut BTreeMap<Uuid, GeometryElement>,
) -> Result<(), HandlerError> {
    let mut params = CValue::Obj(BTreeMap::from([("type".into(), CValue::Str(POINT_SET_TYPE.into()))]));
    loop {
        let page = fid_project_cmd::query::list_result(state, &params, namespace)?;
        let CValue::Arr(rows) = field(&page, "elements")? else { return Err(invalid("InvalidGeometry").into()) };
        for row in rows {
            if ctx.cancel().is_cancelled() {
                return Err(HandlerError::Cancelled);
            }
            let entity = id(row, "id")?;
            if !matches!(field(row, "visible")?, CValue::Bool(true))
                || !matches!(field(row,"state")?, CValue::Str(s) if s=="current")
            {
                elements.remove(&entity);
                continue;
            }
            let (_, value) = valued::current_value(state, &entity, POINT_SET_TYPE, &id(row, "stage")?)?;
            let frame = FrameRef::from_bytes(*id(value, "frame")?.as_bytes());
            let points = points_of(value).map_err(|_| invalid("InvalidGeometry"))?;
            let set = PointSet::from_points(frame, &points).map_err(|_| invalid("InvalidGeometry"))?;
            elements.insert(entity, GeometryElement::PointSet(set));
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
