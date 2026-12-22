//! `construct.sample_surface_points@1` and `construct.extract_edge@1` (W2, D0): surface points and edge
//! curves of nominal geometry, a CAD body or a mesh. Spec nodes `KRN.CONS.DERIV.SPT` and
//! `KRN.CONS.DERIV.EDGE`; the numbers are those of `fid_construct::deriv_spt` and
//! `fid_construct::deriv_edge`.
//!
//! The host finds the geometry ([`NominalSource`]): this crate knows neither where a project keeps its
//! bodies nor how a mesh is stored. Each command makes one element, of type `nominal.surface_points` or
//! `nominal.edge_curves`, whose value ([`value`]) holds the whole result with the element and the digest
//! of the geometry that it was computed from.
//!
//! A parameter that the variant does not use is refused, never ignored.

pub mod value;

mod words;
pub use words::command_defs;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use fid_bus::error::{BusError, Detail, NotFoundReason, ValidationReason};
use fid_bus::handler::{Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::CValue;
use fid_construct::compound::Geometry;
use fid_construct::contract::{run, ConstructError, ConstructParams, Construction, Evaluation, UndefinedReason};
use fid_construct::deriv_edge::EdgeCurves;
use fid_construct::deriv_spt::{SurfacePoints, MAX_QUERIES, TOPO_TOL_M};
use fid_construct::nominal::Nominal;
use fid_fit_cmd::{num, nums, obj, text};
use fid_geo_cad::{Body, EntityIx, Label, TopologyId};
use fid_geo_cmd::valued::{self, Place};
use fid_geo_types::Mesh;
use fid_project::{ElementTypeDef, ElementTypeRegistry, ObservationSource, StageListing, TreeError, TreeEvent, Uuid};
use fid_project_cmd::tree::to_bus_error;
use fid_project_cmd::{BusView, SharedSource};
use fid_types::Digest;

use crate::{construct_error, internal, kernel_id, schema};

/// The command for points, and the type of its event.
pub const SAMPLE: &str = "construct.sample_surface_points@1";
/// The command for edges, and the type of its event.
pub const EXTRACT: &str = "construct.extract_edge@1";
/// The types of the elements, in the order of the commands.
pub const TYPES: [&str; 2] = ["nominal.surface_points", "nominal.edge_curves"];
/// What an entity of the state view is called that holds such a value.
pub const NOMINAL_VALUE_KIND: &str = "value.nominal";
/// The most points of the polylines of one element: with more, an event does not fit into the journal.
pub const MAX_CURVE_POINTS: usize = 50_000;

/// The geometry of an element.
#[derive(Debug, Clone)]
pub enum Shape {
    /// A CAD body.
    Body(Arc<Body>),
    /// A triangle mesh in the coordinates of the project.
    Mesh(Arc<Mesh>),
}

/// The nominal geometry of an element as the host finds it.
#[derive(Debug, Clone)]
pub struct Found {
    /// The digest of the geometry, or of the value that holds it.
    pub digest: Digest,
    /// The frame whose coordinates it has; `None` for those of the project.
    pub frame: Option<Uuid>,
    /// The geometry.
    pub shape: Shape,
}

/// Finds the nominal geometry of an element in the state of a call.
pub trait NominalSource: Send + Sync {
    /// The geometry of `element` in `stage`, or why there is none.
    fn nominal(&self, view: &dyn StateView, element: &Uuid, stage: &Uuid) -> Result<Found, BusError>;
}

/// Which of the two commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum What {
    Points,
    Edges,
}

impl What {
    pub(crate) const ALL: [What; 2] = [What::Points, What::Edges];

    pub(crate) fn of(event_type: &str) -> Option<What> {
        What::ALL.into_iter().find(|w| w.event() == event_type)
    }
    pub(crate) fn event(self) -> &'static str {
        match self {
            What::Points => SAMPLE,
            What::Edges => EXTRACT,
        }
    }
    fn element(self) -> &'static str {
        match self {
            What::Points => TYPES[0],
            What::Edges => TYPES[1],
        }
    }
    /// Each variant with the parameters that it needs and those that it may have.
    pub(crate) fn variants(self) -> [Variant; 3] {
        let of = |name, needs, may| Variant { name, needs, may };
        match self {
            What::Points => [
                of("mesh", &["locations"], &["max_distance"]),
                of("project", &["locations"], &["face", "max_distance", "topo_tol"]),
                of("uv", &["face", "uv"], &["topo_tol"]),
            ],
            What::Edges => [
                of("brep_edge", &["chord_tol", "edge"], &[]),
                of("face_loops", &["chord_tol", "face"], &[]),
                of("mesh_edges", &["dihedral_min"], &[]),
            ],
        }
    }
    /// Every parameter that one of the variants has, in the order of their names.
    pub(crate) fn names(self) -> &'static [&'static str] {
        match self {
            What::Points => &["face", "locations", "max_distance", "topo_tol", "uv"],
            What::Edges => &["chord_tol", "dihedral_min", "edge", "face"],
        }
    }
}

/// A variant and its parameters.
pub(crate) struct Variant {
    pub(crate) name: &'static str,
    pub(crate) needs: &'static [&'static str],
    pub(crate) may: &'static [&'static str],
}

// ------------------------------------------------------------------ the parameters

type Object = BTreeMap<String, CValue>;

fn given<'o>(o: &'o Object, key: &str) -> Option<&'o CValue> {
    o.get(key).filter(|v| !matches!(v, CValue::Null))
}

/// A positive number, or `None` if the call has none.
fn size(o: &Object, key: &str) -> Result<Option<f64>, BusError> {
    match given(o, key) {
        None => Ok(None),
        Some(CValue::Num(x)) if x.is_finite() && *x >= 0.0 && (*x > 0.0 || key == "max_distance") => Ok(Some(*x)),
        Some(_) if key == "max_distance" => Err(schema("max_distance must be a number that is not negative")),
        Some(_) => Err(schema(&format!("{key} must be a number greater than 0"))),
    }
}

fn needed(o: &Object, key: &str) -> Result<f64, BusError> {
    size(o, key)?.ok_or_else(|| schema(&format!("{key} must be there")))
}

/// A list of tuples of `N` numbers.
fn tuples<const N: usize>(o: &Object, key: &str) -> Result<Vec<[f64; N]>, BusError> {
    let bad = || schema(&format!("{key} must be a list of 1 to {MAX_QUERIES} entries of {N} numbers"));
    let Some(CValue::Arr(list)) = given(o, key) else { return Err(bad()) };
    if list.is_empty() || list.len() > MAX_QUERIES {
        return Err(bad());
    }
    let one = |v: &CValue| -> Option<[f64; N]> {
        let CValue::Arr(a) = v else { return None };
        let a: Option<Vec<f64>> =
            a.iter().map(|x| if let CValue::Num(x) = x { Some(*x).filter(|x| x.is_finite()) } else { None }).collect();
        a?.try_into().ok()
    };
    list.iter().map(one).collect::<Option<Vec<_>>>().ok_or_else(bad)
}

/// The face or the edge that the call names at `key`, by its label or its UUID.
fn entity(body: &Body, o: &Object, key: &str) -> Result<TopologyId, BusError> {
    let Some(CValue::Str(name)) = given(o, key) else { return Err(schema(&format!("{key} must be a text"))) };
    let label = Label::new(name).map(TopologyId::Imported);
    let uuid = Uuid::parse(name).ok().map(|u| TopologyId::Derived(*u.as_bytes()));
    let mut there: Vec<TopologyId> =
        [label, uuid].into_iter().flatten().filter(|id| body.lookup(id).is_some()).collect();
    match (there.pop(), there.pop()) {
        (Some(id), None) => match (key, body.lookup(&id)) {
            ("face", Some(EntityIx::Face(_))) | ("edge", Some(EntityIx::Edge(_))) => Ok(id),
            _ => Err(schema(&format!("{key} names something of the body that is no {key}"))),
        },
        (Some(_), Some(_)) => Err(schema(&format!("{key} is both the label of one entity and the UUID of another"))),
        // The name is not repeated: it is the text of the caller.
        _ => Err(BusError::NotFound(
            NotFoundReason::UnknownEntity,
            Detail::new(&format!("the body has no {key} with that label or UUID (unknown_{key})")),
        )),
    }
}

/// Refuses a call without a parameter that the variant needs, or with one that it does not use.
fn fits(what: What, o: &Object) -> Result<Variant, BusError> {
    let Some(CValue::Str(name)) = o.get("variant") else { return Err(schema("variant must be a text")) };
    let variant = what.variants().into_iter().find(|v| v.name == name);
    let variant = variant.ok_or_else(|| schema("variant is not one of the variants"))?;
    for key in what.names() {
        let (there, needs) = (given(o, key).is_some(), variant.needs.contains(key));
        if needs && !there {
            return Err(schema(&format!("the variant {} needs {key}", variant.name)));
        }
        if there && !needs && !variant.may.contains(key) {
            return Err(schema(&format!("the variant {} does not use {key}", variant.name)));
        }
    }
    Ok(variant)
}

// ------------------------------------------------------------------ the commands

/// What stops a call that is not a fault: the caller.
fn stopped(e: ConstructError) -> HandlerError {
    match e {
        ConstructError::Cancelled => HandlerError::Cancelled,
        ConstructError::Undefined { reason: UndefinedReason::NoCurve } => {
            schema("there is no curve in space to extract: the face has no boundary, or an edge of it has none").into()
        }
        ConstructError::Num(e) => schema(&format!("a number of the call or of the geometry: {e}")).into(),
        e => construct_error(&e).into(),
    }
}

fn evaluated(c: &dyn Construction, params: &ConstructParams, nominal: Nominal) -> Result<Evaluation, HandlerError> {
    run(c, &[nominal.input()], params).map_err(stopped)
}

/// Runs one of the commands on the state `view`: the event of the new element.
pub(crate) fn run_nominal(
    what: What,
    view: &dyn StateView,
    call: &CValue,
    namespace: Uuid,
    source: &mut dyn ObservationSource,
    host: &dyn NominalSource,
    stop: Arc<dyn Fn() -> bool + Send + Sync>,
) -> Result<TreeEvent, HandlerError> {
    let CValue::Obj(o) = call else { return Err(schema("parameters must be an object").into()) };
    let tree_error = |e: TreeError| to_bus_error(&e);
    let variant = fits(what, o)?;
    let id = if let Some(CValue::Str(s)) = o.get("nominal") { Uuid::parse(s).ok() } else { None };
    let id = id.ok_or_else(|| schema("nominal must be a UUID"))?;
    let element = kernel_id(&id)?;
    let stage = StageListing::read(&BusView(view), namespace).map_err(tree_error)?.active_stage;
    // The numbers of the call first: a large body is not read for a call that cannot run.
    let tol = size(o, "topo_tol")?.unwrap_or(TOPO_TOL_M);
    let max = size(o, "max_distance")?;
    let made = |e: ConstructError| stopped(e);
    enum Asked {
        Points(Box<SurfacePoints>),
        Edges(EdgeCurves),
    }
    let asked = match variant.name {
        "uv" => Asked::Points(Box::new(SurfacePoints::uv(element, &tuples(o, "uv")?, tol).map_err(made)?)),
        "project" => {
            let c = SurfacePoints::project(element, &tuples(o, "locations")?, tol, max).map_err(made)?;
            Asked::Points(Box::new(c))
        }
        "mesh" => Asked::Points(Box::new(SurfacePoints::mesh(element, &tuples(o, "locations")?, max).map_err(made)?)),
        "brep_edge" => Asked::Edges(EdgeCurves::brep_edge(element, needed(o, "chord_tol")?).map_err(made)?),
        "face_loops" => Asked::Edges(EdgeCurves::face_loops(element, needed(o, "chord_tol")?).map_err(made)?),
        _ => Asked::Edges(EdgeCurves::mesh_edges(element, needed(o, "dihedral_min")?).map_err(made)?),
    };
    let Found { digest, frame, shape } = host.nominal(view, &id, &stage)?;
    let on_mesh = matches!(variant.name, "mesh" | "mesh_edges");
    let nominal = match shape {
        Shape::Mesh(mesh) if on_mesh => Nominal::Mesh(mesh),
        Shape::Body(body) if !on_mesh => match (given(o, "face"), given(o, "edge")) {
            (Some(_), _) => Nominal::Face { face: entity(&body, o, "face")?, body },
            (_, Some(_)) => Nominal::Edge { edge: entity(&body, o, "edge")?, body },
            _ => Nominal::Body(body),
        },
        Shape::Mesh(_) => {
            return Err(schema(&format!("{id} is a mesh, and the variant {} takes a CAD body", variant.name)).into())
        }
        Shape::Body(_) => {
            return Err(schema(&format!("{id} is a CAD body, and the variant {} takes a mesh", variant.name)).into())
        }
    };
    let evaluation = match asked {
        Asked::Points(c) => {
            let c = c.until(stop);
            evaluated(&c, c.params(), nominal)?
        }
        Asked::Edges(c) => evaluated(&c, c.params(), nominal)?,
    };
    let mut value = match evaluation.output().as_compound() {
        Some(Geometry::SurfacePoints(points)) => value::of_points(points),
        Some(Geometry::EdgeCurves(curves)) => {
            let points: usize = curves.curves.iter().map(|c| c.points.len()).sum();
            if points > MAX_CURVE_POINTS {
                let m = format!("the curves have {points} points, and an element holds at most {MAX_CURVE_POINTS}; take a larger tolerance or angle, or one edge at a time");
                return Err(BusError::Validation(ValidationReason::InputLimit, Detail::new(&m)).into());
            }
            value::of_curves(curves)
        }
        _ => return Err(internal("the construction gave another result than its command makes").into()),
    };

    let mut stands: Object = BTreeMap::from([("variant".to_string(), text(variant.name))]);
    for key in what.names() {
        let v = match given(o, key) {
            // Without the sign of a zero, as the construction takes them.
            Some(CValue::Num(x)) => num(*x + 0.0),
            Some(CValue::Arr(_)) if *key == "uv" => CValue::Arr(tuples::<2>(o, key)?.iter().map(|q| nums(q)).collect()),
            Some(CValue::Arr(_)) => CValue::Arr(tuples::<3>(o, key)?.iter().map(|q| nums(q)).collect()),
            Some(v) => v.clone(),
            None if *key == "topo_tol" && variant.may.contains(key) => num(tol),
            None => CValue::Null,
        };
        stands.insert((*key).to_string(), v);
    }
    let stands = CValue::Obj(stands);
    let role = evaluation.decl().inputs().iter().next().map(|r| r.role().as_str().to_string()).unwrap_or_default();
    let input = obj([("digest", text(digest.as_str())), ("element", text(&id.to_string())), ("role", text(&role))]);
    value.extend([
        ("frame".to_string(), frame.map_or(CValue::Null, |f| text(&f.to_string()))),
        ("algorithm".to_string(), text(&evaluation.decl().algorithm().to_string())),
        ("inputs".to_string(), CValue::Arr(vec![input])),
        ("output_digest".to_string(), text(evaluation.output_digest().as_str())),
        ("params_digest".to_string(), text(valued::digest_of(&stands).map_err(tree_error)?.as_str())),
        ("params".to_string(), stands),
    ]);
    let place = Place::of_call(&BusView(view), o, stage, namespace, source).map_err(tree_error)?;
    Ok(place.event(what.event(), CValue::Obj(value)).map_err(tree_error)?)
}

// ------------------------------------------------------------------ what the events mean

/// The digest and the value that an event of one of the commands brings; `None` for another event.
pub(crate) fn value_of<'b>(event_type: &str, body: &'b CValue) -> Option<Result<(Digest, &'b CValue), TreeError>> {
    let what = What::of(event_type)?;
    Some(valued::read(event_type, body).and_then(|(digest, v)| value::check(what, v).map(|()| (digest, v))))
}

fn translate(what: What, body: &CValue) -> Result<Vec<TreeEvent>, TreeError> {
    let (_, v) = valued::read(what.event(), body)?;
    value::check(what, v)?;
    valued::tree_events(what.event(), body, what.element())
}

/// Registers the two events and the two element types.
pub(crate) fn register_types(registry: &mut ElementTypeRegistry) -> Result<(), TreeError> {
    for (what, node) in What::ALL.into_iter().zip(["KRN.CONS.DERIV.SPT", "KRN.CONS.DERIV.EDGE"]) {
        let schema = obj([("type", text("object")), ("description", text(&format!("The value of {node}.")))]);
        registry.register(ElementTypeDef::new(what.element(), schema, "nominal")?)?;
    }
    registry.register_event(SAMPLE, |b| translate(What::Points, b))?;
    registry.register_event(EXTRACT, |b| translate(What::Edges, b))
}

// ------------------------------------------------------------------ bus

/// The handler of one of the two commands.
struct NominalHandler {
    what: What,
    namespace: Uuid,
    source: SharedSource,
    host: Arc<dyn NominalSource>,
}

impl fmt::Debug for NominalHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NominalHandler").field("what", &self.what).finish_non_exhaustive()
    }
}

/// The result of the command: the value without the parameters, which stand in the project.
fn result_of(what: What, body: &CValue) -> Result<CValue, BusError> {
    let read = value_of(what.event(), body).ok_or_else(|| internal("another event"))?;
    let (digest, value) = read.map_err(|e| to_bus_error(&e))?;
    let (CValue::Obj(body), CValue::Obj(value)) = (body, value) else { return Err(internal("not an object")) };
    let mut out = value.clone();
    out.remove("params");
    out.remove("params_digest");
    out.insert("digest".to_string(), text(digest.as_str()));
    out.insert("element".to_string(), body.get("id").cloned().unwrap_or(CValue::Null));
    Ok(CValue::Obj(out))
}

impl Handler for NominalHandler {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let mut source =
            self.source.lock().map_err(|_| HandlerError::Failed(Detail::new("observation source lock poisoned")))?;
        let cancel = ctx.cancel().clone();
        let stop = Arc::new(move || cancel.is_cancelled());
        let host = self.host.as_ref();
        let made = run_nominal(self.what, view, params.value(), self.namespace, &mut *source, host, stop)?;
        let result = result_of(self.what, &made.body)?;
        Ok((vec![Event::new(EventType::new(&made.event_type)?, made.body)], Some(result)))
    }
}

/// Registers the two commands with their handlers. `host` finds the geometry.
pub fn register(
    set: &mut HandlerSet,
    namespace: Uuid,
    source: &SharedSource,
    host: &Arc<dyn NominalSource>,
) -> Result<(), BusError> {
    let defs = command_defs().map_err(|e| internal(&format!("definitions on nominal geometry: {e}")))?;
    for (what, def) in What::ALL.into_iter().zip(defs) {
        let handler = NominalHandler { what, namespace, source: Arc::clone(source), host: Arc::clone(host) };
        set.register(def, Box::new(handler))?;
    }
    Ok(())
}
