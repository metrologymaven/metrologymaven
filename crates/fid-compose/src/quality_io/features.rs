//! Decode active fitted and constructed features. The project given-point and
//! construction commands use the world frame and SI coordinates. A fit names
//! its exact input digest so later point edits cannot alter an old extent.
use super::*;
use fid_bus::handler::EntityId;
use fid_canon::CValue::Arr;
use fid_fit::contract::FittedFeature as F;
use fid_geo_cmd::given::{points_of, POINT_SET_VALUE_KIND};
use fid_geo_frame::FrameId;
use fid_geo_nurbs::{AnalyticError, Circle, Cone, Cylinder, Line, Placement, Plane, Sphere};
use fid_io_cad_export::{
    stepw::{Document, Selected},
    ElementInput, Geometry as G,
};
use fid_io_reg::env::export::ExportParams;
use std::collections::BTreeSet;

fn perpendicular([x, y, z]: [f64; 3]) -> Result<[f64; 3], BusError> {
    let [a, b, c] = if x.abs() > z.abs() { [-y, x, 0.] } else { [0., -z, y] };
    let n = fid_num::f::sqrt(a * a + b * b + c * c).map_err(|_| bad("invalid direction"))?;
    if n == 0. {
        return Err(bad("zero direction"));
    }
    Ok([a / n, b / n, c / n])
}
// Fit coordinates are local to the recorded projection plane. A point
// includes the plane origin and a tangent vector never does.
fn lift(f: F, body: &Fields) -> Result<F, BusError> {
    use fid_fit_cmd::shape::{exactly, vector};
    if !matches!(f, F::Line2 { .. } | F::Circle2 { .. }) {
        return Ok(f);
    }
    let plane = exactly(body.get("frame"), "frame", &["origin", "u", "v"]).map_err(bad)?;
    let o = vector::<3>(plane, "origin").map_err(bad)?;
    let u = vector::<3>(plane, "u").map_err(bad)?;
    let v = vector::<3>(plane, "v").map_err(bad)?;
    let project = |[x, y]: [f64; 2], origin: [f64; 3]| std::array::from_fn(|i| origin[i] + u[i] * x + v[i] * y);
    Ok(match f {
        F::Line2 { p, d } => F::Line3 { p: project(p, o), d: project(d, [0.; 3]) },
        F::Circle2 { c, r } => F::Circle3 {
            c: project(c, o),
            r,
            n: [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]],
        },
        other => other,
    })
}
fn geometry(f: F) -> Result<Option<G>, BusError> {
    let invalid = |e: AnalyticError| bad(e);
    let frame = |p, n| Placement::new(p, n, perpendicular(n)?).map_err(invalid);
    Ok(Some(match f {
        F::Point { c } => G::Point(c),
        F::Line3 { p, d } => G::Line(Line::new(Placement::new(p, perpendicular(d)?, d).map_err(invalid)?)),
        F::Plane { p, n } => G::Plane(Plane::new(frame(p, n)?)),
        F::Circle3 { c, n, r } => G::Circle(Circle::new(frame(c, n)?, r).map_err(invalid)?),
        F::Sphere { c, r } => G::Sphere(Sphere::new(frame(c, [0., 0., 1.])?, r).map_err(invalid)?),
        F::Cone { apex, d, half_angle } => G::Cone(Cone::new(frame(apex, d)?, 0., half_angle).map_err(invalid)?),
        F::Cylinder { p, d, r } => G::Cylinder(Cylinder::new(frame(p, d)?, r).map_err(invalid)?),
        _ => return Ok(None),
    }))
}
fn points(view: &dyn StateView, body: &Fields) -> Result<Option<Vec<[f64; 3]>>, BusError> {
    let Some(Obj(input)) = body.get("input") else { return Ok(None) };
    let Some(Str(digest)) = input.get("digest") else { return Err(bad("feature input digest missing")) };
    let value = view
        .entity(&EntityId::new(digest)?)
        .filter(|e| e.kind == POINT_SET_VALUE_KIND)
        .ok_or_else(|| bad("fit points missing"))?;
    Ok(Some(points_of(value.body).map_err(bad)?))
}

pub(super) fn plan(
    host: &Host,
    view: &dyn StateView,
    tree: &Tree,
    value: &CValue,
) -> Result<(ExportParams, Document), BusError> {
    let Obj(args) = value else { return Err(bad("bad_params")) };
    let Some(Arr(ids)) = args.get("elements") else { return Err(bad("missing elements")) };
    let mut seen = BTreeSet::new();
    let mut data = vec![];
    let geometry_state = host.geometry.snapshot(view)?;
    for id in ids {
        let Str(id) = id else { return Err(bad("bad ID")) };
        let id = Uuid::parse(id).map_err(|_| bad("bad ID"))?;
        if !seen.insert(id) {
            return Err(bad(format!("duplicate_element {id}")));
        }
        let Some(e) = tree.element(&id) else {
            if !geometry_state.tree.contains_key(&id) {
                return Err(bad(format!("element_not_found {id}")));
            }
            data.push((id, "", None, None));
            continue;
        };
        let mut support = None;
        let geom = if e.type_id().starts_with("feature.") {
            let (_, v) = fid_geo_cmd::valued::current_value(view, &id, e.type_id(), &tree.active_stage())?;
            let Obj(body) = v else { return Err(bad("invalid feature")) };
            let feature = fid_fit_cmd::shape::feature_of(body.get("feature")).map_err(bad)?;
            let g = geometry(lift(feature, body)?)?;
            if g.as_ref().is_some_and(|g| g.kind().extent_kind().is_some()) {
                support = points(view, body)?;
            }
            g
        } else {
            None
        };
        data.push((id, e.name().as_untrusted_str(), geom, support));
    }
    let available = data
        .iter()
        .map(|(element, name, g, points)| match g {
            Some(geom) => Selected::Element(ElementInput {
                element: *element,
                name,
                frame: FrameId::WORLD,
                geom,
                extent: None,
                points: points.as_deref(),
            }),
            None => Selected::Unsupported(*element),
        })
        .collect::<Vec<_>>();
    // The export event journals this exact UTC with its writer options. The
    // bus independently timestamps the later append under its commit lock.
    let now = crate::observe::utc_now()?;
    stepw::export_plan(&geometry_state.frames, &available, &now, &host.version(), value).map_err(|e| match e.element {
        Some(id) => bad(format!("{} {id}", e.code)),
        None => bad(e.code),
    })
}
