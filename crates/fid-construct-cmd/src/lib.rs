//! The construction operations as commands: `construct.intersect_elements@1`,
//! `construct.project_element@1`, `construct.offset_element@1`, `construct.midpoint_elements@1`,
//! `construct.symmetry_elements@1` and `construct.bisect_elements@1`. Spec node `KRN.CONS.OPS.CMD`
//! (CONSTITUTION C1: every number comes from the kernel, C3: the journal holds what was computed
//! from what, §8 no panics).
//!
//! The operations are in `fid-construct`, which knows neither the bus nor a project. Here is what a
//! command adds:
//!
//! 1. It finds the inputs, which are features of the project, each with the value that its slot in
//!    the active stage names. A fitted feature and a constructed one are the same to it.
//! 2. It runs the operation; `fid_construct::ops_table` says which algorithm that is.
//! 3. It gives one event with the name of the command: a new element of type `feature.<primitive>`
//!    whose value is the result with everything that it was computed from ([`value_of`]).
//!
//! A dry run does the same and commits nothing.
//!
//! A `line2` and a `circle2` are refused: their numbers are coordinates in a plane of their own, and
//! two of them would be compared as if they had the same one.
//!
//! # The value
//!
//! An object with these members. Lengths are in metres, angles in radians.
//!
//! | member | what |
//! |---|---|
//! | `algorithm` | the algorithm ID, `construct.intersect.plane_plane@1.0.0` |
//! | `inputs` | for each input the element, the digest of its value, and its role, in the order in which the algorithm took them; and `optimum` for a fit that is not proven to be the best one and for a feature made from one |
//! | `swapped` | whether that is the other order than in the call |
//! | `params`, `params_digest` | the two thresholds, defaults too, `toward` or null, the named `values` of the call, and the digest of it all |
//! | `reversed` | whether the stored direction that decides points away from `toward`: then the algorithm got the other sign of `distance` or the other `branch`, or the distance of a projection was given the other sign |
//! | `feature` | `kind` and the numbers of the feature ([`fid_fit_cmd::shape::feature_value`]) |
//! | `diagnostics` | what the algorithm measured beside it (`fid_construct::ops_table::Diagnostics`), each one only where it is measured |
//! | `output_digest` | the digest of the exact result, every bit of each number |
//!
//! [`shape::check`] says what a value has to look like.

pub mod build;
pub mod centres;
pub mod defs;
pub mod infer;
pub mod nominal;
pub mod relate;
pub mod shape;
mod shapes;

use std::collections::BTreeMap;
use std::f64::consts::FRAC_PI_2;
use std::fmt;
use std::sync::Arc;

use fid_bus::error::{BusError, Detail, InternalReason, PreconditionReason, ValidationReason};
use fid_bus::handler::{
    EntityId, Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams,
};
use fid_canon::CValue;
use fid_construct::contract::{ConstructError, ConstructParams, DependencyDecl, ElementGeom, ElementId, Measure};
use fid_construct::ops_intquad::{plane_axis_angles, ALG_INTERSECT_PLANE_CYLINDER, PARAM_BRANCH};
use fid_construct::ops_table::{
    construct_toward, rows_for, Constructed, Diagnostics, Op, OpsError, ParamSpec, SupportRow, TableKind, PARAM_TOWARD,
    PARAM_VARIANT, SUPPORT,
};
use fid_fit::contract::{FittedFeature, Primitive};
use fid_fit_cmd::shape::{feature_of, feature_value};
use fid_fit_cmd::{element_type, num, nums, obj, text, FEATURE_VALUE_KIND};
use fid_geo_cmd::valued::{self, Place};
use fid_project::{ElementTypeRegistry, ObservationSource, StageListing, TreeError, TreeEvent, Uuid};
use fid_project_cmd::tree::to_bus_error;
use fid_project_cmd::{BusView, SharedSource};
use fid_types::Digest;

pub mod compound;
pub use defs::command_defs;

/// What the type of every element with a feature starts with.
const FEATURE: &str = "feature.";
/// The angular threshold of a call that names none, in radians, where it is the largest angle that
/// still counts as parallel: a fifth of an arc second.
pub const ANGULAR_THRESHOLD: f64 = 1e-6;
/// The same where it is the smallest angle from a case without a result, and the largest angle from
/// square at which a plane cuts a circle from a cylinder, or from parallel at which a circle stays one
/// on a plane, whatever the call names: at 1e-3 the long half
/// axis is longer than the radius by half a millionth. At 1e-3, 1 um of noise in the
/// features moves the result by about 1 mm.
pub const SMALLEST_ANGLE: f64 = 1e-3;
/// The distance threshold of a call that names none, in metres.
pub const DISTANCE_THRESHOLD: f64 = 1e-9;
/// The features that a construction takes: those in space that a project can have.
pub const IN_SPACE: [Primitive; 10] = [
    Primitive::Point,
    Primitive::Line3,
    Primitive::Plane,
    Primitive::Circle3,
    Primitive::Sphere,
    Primitive::Ellipse,
    Primitive::Cylinder,
    Primitive::Cone,
    Primitive::Slot,
    Primitive::Rectangle,
];
/// The features that an operation of [`Op`] makes.
pub const MADE: [Primitive; 6] =
    [Primitive::Point, Primitive::Line3, Primitive::Plane, Primitive::Circle3, Primitive::Sphere, Primitive::Ellipse];

/// Whether a command runs this row of the support table. Those with features in a plane of their own do
/// not count. The two cuts of a cone wait:
///
/// - a line meets a cone twice, and the stored direction that keeps the two apart is not known to a
///   caller ([`SupportRow::direction_input`] has none for it);
/// - a plane within `angular_threshold` of square to a cone gives a circle around its axis. At 1e-3 rad,
///   50 mm below the apex of a cone of 90 degrees, the centre is off by 50 um.
pub fn runs(row: &SupportRow) -> bool {
    !row.kinds.iter().any(|k| matches!(k, TableKind::Is(Primitive::Line2 | Primitive::Circle2 | Primitive::Cone)))
}
/// The events, one for each command and with its name: the operations in the order of [`Op::ALL`], the
/// relationships, the fit through centres, the builds in the order of [`build::COMMANDS`], and the two on
/// nominal geometry.
pub const EVENTS: [&str; 19] = [
    Op::Bisect.command(),
    Op::Intersect.command(),
    Op::Midpoint.command(),
    Op::Offset.command(),
    Op::Project.command(),
    Op::Symmetry.command(),
    relate::RELATE,
    centres::FIT_CENTRES,
    build::COMMANDS[0].1,
    build::COMMANDS[1].1,
    build::COMMANDS[2].1,
    build::COMMANDS[3].1,
    build::COMMANDS[4].1,
    build::COMMANDS[5].1,
    build::COMMANDS[6].1,
    build::COMMANDS[7].1,
    build::COMMANDS[8].1,
    nominal::SAMPLE,
    nominal::EXTRACT,
];

/// The angular threshold of a call of `op` that names none.
pub fn angular_default(op: Op) -> f64 {
    match op {
        Op::Symmetry => ANGULAR_THRESHOLD,
        Op::Bisect | Op::Intersect | Op::Midpoint | Op::Offset | Op::Project => SMALLEST_ANGLE,
    }
}

/// The operation whose command makes events of this type.
pub fn op_of_event(event_type: &str) -> Option<Op> {
    Op::ALL.into_iter().find(|op| op.command() == event_type)
}

/// The digest and the value that an event brings, and the kind of the entity that holds the value.
pub type Brought<'b> = (Digest, &'b CValue, &'static str);

/// What an event of this crate brings; `None` for another event.
pub fn value_of_event<'b>(event_type: &str, body: &'b CValue) -> Option<Result<Brought<'b>, TreeError>> {
    if event_type == relate::RELATE {
        return Some(relate::value_of(body).map(|(digest, value)| (digest, value, relate::RELATION_VALUE_KIND)));
    }
    if event_type == centres::FIT_CENTRES {
        return Some(centres::value_of(body).map(|(digest, value)| (digest, value, FEATURE_VALUE_KIND)));
    }
    if let Some(makes) = build::made_by(event_type) {
        return Some(build::value_of(makes, body).map(|(digest, value)| (digest, value, FEATURE_VALUE_KIND)));
    }
    if let Some(read) = nominal::value_of(event_type, body) {
        return Some(read.map(|(digest, value)| (digest, value, nominal::NOMINAL_VALUE_KIND)));
    }
    let op = op_of_event(event_type)?;
    Some(value_of(op, body).map(|(digest, value)| (digest, value, FEATURE_VALUE_KIND)))
}

// ------------------------------------------------------------------ refusals

fn schema(m: &str) -> BusError {
    BusError::Validation(ValidationReason::Schema, Detail::new(m))
}

fn internal(m: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(m))
}

/// The bus error of an operation that gives no feature. What the call asks for and the table does not
/// have is a fault of the call. Features that have no such result, or none that can be trusted, are a
/// state of the project. The rest is a fault of the computation.
fn ops_error(e: &OpsError) -> BusError {
    let m = e.to_string();
    match e {
        OpsError::UnsupportedPair { .. } => schema(&m),
        OpsError::Construct { error, .. } => classed(error, &m),
    }
}

/// The same for an error without an operation.
fn construct_error(e: &ConstructError) -> BusError {
    classed(e, &e.to_string())
}

fn classed(e: &ConstructError, m: &str) -> BusError {
    match e {
        ConstructError::InputCount { .. }
        | ConstructError::InvalidParams { .. }
        | ConstructError::MissingParam { .. }
        | ConstructError::WrongInputKind { .. } => schema(m),
        ConstructError::Undefined { .. } | ConstructError::IllConditioned(_) | ConstructError::Mismatch(_) => {
            BusError::Precondition(PreconditionReason::False, Detail::new(m))
        }
        _ => BusError::Internal(InternalReason::HandlerFailed, Detail::new(m)),
    }
}

/// The same with the inputs at hand. For features that have to be parallel the kernel measures from
/// square, for two axes it gives a ratio, and for two circles one gap with two meanings. None of that
/// says much to a reader, so this names the deviation and the limit.
fn refusal(op: Op, inputs: &[Input], params: &ConstructParams, e: &OpsError) -> BusError {
    let circles = inputs.iter().all(|i| i.feature.primitive() == Primitive::Circle3);
    let (angle, distance) = (params.angular_threshold(), params.distance_threshold());
    let OpsError::Construct { error, .. } = e else {
        // A cone, a slot and the like have a point or a line that can stand for them.
        let takes = |k: Primitive| SUPPORT.iter().any(|r| r.op == op && runs(r) && r.kinds.contains(&TableKind::Is(k)));
        let wanted: Vec<_> = [Primitive::Point, Primitive::Line3].into_iter().filter(|k| takes(*k)).collect();
        let odd = inputs.iter().map(|i| i.feature.primitive()).filter(|k| !takes(*k) && op != Op::Midpoint);
        let hint = odd.map(|k| build::way_out(&wanted, k)).find(|h| !h.is_empty()).unwrap_or("");
        return schema(&format!("{e}{hint}"));
    };
    let m = match (op, error) {
        (Op::Symmetry, ConstructError::IllConditioned(c)) if c.measure() == Measure::Ratio => {
            let apart = if c.value() > 0.0 { format!("{:.3e} m", distance / c.value()) } else { "some way".to_string() };
            format!("the axes of the two circles are {apart} apart, and distance_threshold allows {distance:e} m")
        }
        (Op::Symmetry, ConstructError::IllConditioned(c)) | (Op::Intersect, ConstructError::IllConditioned(c))
            if c.measure() == Measure::Angle && (circles || op == Op::Symmetry) =>
        {
            let off = FRAC_PI_2 - c.value();
            format!("the features are {off:.3e} rad from parallel, and angular_threshold allows {angle:e} rad")
        }
        (Op::Intersect, ConstructError::Undefined { .. }) if circles => format!(
            "{e}. If the gap is larger than distance_threshold, {distance:e} m, it may be the distance between the planes of the two circles; a larger distance_threshold takes them as one"
        ),
        _ => return ops_error(e),
    };
    BusError::Precondition(PreconditionReason::False, Detail::new(&m))
}

// ------------------------------------------------------------------ parameters

/// The named parameters of any algorithm of `op`, each once, by name. Two algorithms of one operation
/// that share a name mean the same by it.
pub fn named_params(op: Op) -> Vec<&'static ParamSpec> {
    let mut out: BTreeMap<&str, &ParamSpec> = BTreeMap::new();
    for p in SUPPORT.iter().filter(|r| r.op == op).flat_map(|r| r.params) {
        out.entry(p.name).or_insert(p);
    }
    out.into_values().collect()
}

/// The direction `toward` of a call, if it names one.
fn toward_of(o: &BTreeMap<String, CValue>) -> Result<Option<[f64; 3]>, BusError> {
    let bad = || schema("toward must be three numbers");
    match o.get(PARAM_TOWARD) {
        None | Some(CValue::Null) => Ok(None),
        Some(CValue::Arr(a)) => match a.as_slice() {
            [CValue::Num(x), CValue::Num(y), CValue::Num(z)] => Ok(Some([*x, *y, *z])),
            _ => Err(bad()),
        },
        Some(_) => Err(bad()),
    }
}

/// Whether a member of a value is three numbers.
fn is_vector(v: &CValue) -> bool {
    matches!(v, CValue::Arr(a) if matches!(a.as_slice(), [CValue::Num(_), CValue::Num(_), CValue::Num(_)]))
}

/// The thresholds, the named values and the side of the call, and the same as they stand in the value.
fn params_of(op: Op, o: &BTreeMap<String, CValue>) -> Result<(ConstructParams, Option<[f64; 3]>, CValue), BusError> {
    let invalid = |e: ConstructError| ops_error(&e.into());
    let threshold = |key: &str, default: f64| match o.get(key) {
        None | Some(CValue::Null) => Ok(default),
        Some(CValue::Num(x)) => Ok(*x),
        Some(_) => Err(schema(&format!("{key} must be a number"))),
    };
    let angular = threshold("angular_threshold", angular_default(op))?;
    let distance = threshold("distance_threshold", DISTANCE_THRESHOLD)?;
    let mut params = ConstructParams::new(angular, distance).map_err(invalid)?;
    let mut values = BTreeMap::new();
    for spec in named_params(op) {
        let given = match o.get(spec.name) {
            None | Some(CValue::Null) => continue,
            Some(v) => v,
        };
        let value = match given {
            CValue::Num(x) if spec.choices.is_empty() => Some(*x),
            CValue::Bool(b) => spec.choice(if *b { "true" } else { "false" }),
            CValue::Str(s) => spec.choice(s),
            _ => None,
        };
        let value = value.ok_or_else(|| schema(&format!("{} is not one of its values", spec.name)))?;
        params = params.with(spec.name, spec.kind, value).map_err(invalid)?;
        values.insert(spec.name.to_string(), if let CValue::Num(x) = given { num(*x) } else { given.clone() });
    }
    let toward = toward_of(o)?;
    let stands = obj([
        ("angular_threshold", num(angular)),
        ("distance_threshold", num(distance)),
        ("toward", toward.map_or(CValue::Null, |t| nums(&t))),
        ("values", CValue::Obj(values)),
    ]);
    Ok((params, toward, stands))
}

// ------------------------------------------------------------------ the inputs

/// One input: the element, the digest of its value, and its feature.
struct Input {
    element: Uuid,
    digest: Digest,
    feature: FittedFeature,
    /// What has to go on with the feature ([`shape::doubt`]).
    doubt: Option<&'static str>,
}

fn input(view: &dyn StateView, element: &Uuid, stage: &Uuid) -> Result<Input, BusError> {
    let kind = view.entity(&EntityId::new(&element.to_string())?).map(|e| e.kind);
    let Some(kind) = kind.filter(|k| k.starts_with(FEATURE)) else {
        let m = format!("{element} is not a feature of this project");
        return Err(BusError::Validation(ValidationReason::BadReference, Detail::new(&m)));
    };
    let slug = kind.strip_prefix(FEATURE).unwrap_or(kind);
    if !IN_SPACE.iter().any(|p| p.slug() == slug) {
        let m = match Primitive::parse(slug) {
            Some(Primitive::Line2 | Primitive::Circle2) => format!(
                "{element} is a {slug}, whose numbers are coordinates in a plane of its own; a construction takes features in space"
            ),
            _ => format!("{element} is a {slug}, which no construction takes yet"),
        };
        return Err(schema(&m));
    }
    let (digest, value) = valued::current_value(view, element, kind, stage)?;
    let doubt = shape::doubt(value);
    let feature = if let CValue::Obj(o) = value { o.get("feature") } else { None };
    let feature = feature_of(feature).map_err(|e| internal(&format!("{element}: {e}")))?;
    Ok(Input { element: *element, digest, feature, doubt })
}

/// The inputs as the kernel took them, as they stand in a value.
fn used(decl: &DependencyDecl, inputs: &[Input]) -> Result<CValue, BusError> {
    let by_id: BTreeMap<String, &Input> = inputs.iter().map(|i| (i.element.to_string(), i)).collect();
    let mut used = Vec::new();
    for r in decl.inputs() {
        let id = r.id().to_text();
        let of = by_id.get(&id).ok_or_else(|| internal("the operation names an input that it did not get"))?;
        let mut one = BTreeMap::from([
            ("digest".to_string(), text(of.digest.as_str())),
            ("element".to_string(), text(&id)),
            ("role".to_string(), text(r.role().as_str())),
        ]);
        if let Some(says) = of.doubt {
            one.insert(shape::OPTIMUM.to_string(), text(says));
        }
        used.push(CValue::Obj(one));
    }
    Ok(CValue::Arr(used))
}

/// An element as the kernel names it.
fn kernel_id(element: &Uuid) -> Result<ElementId, BusError> {
    ElementId::parse(&element.to_string()).map_err(|e| construct_error(&e))
}

// ------------------------------------------------------------------ the value

/// What an algorithm measured, by the names of `Diagnostics`. The pattern names each field, so that a
/// new one cannot go missing.
fn diagnostics_value(d: &Diagnostics) -> CValue {
    let Diagnostics {
        skew_distance,
        angle,
        angle_to_normal,
        tangency_margin,
        signed_distance,
        distance,
        axis_distance,
    } = d;
    let all = [
        ("angle", angle),
        ("angle_to_normal", angle_to_normal),
        ("axis_distance", axis_distance),
        ("distance", distance),
        ("signed_distance", signed_distance),
        ("skew_distance", skew_distance),
        ("tangency_margin", tangency_margin),
    ];
    CValue::Obj(all.into_iter().filter_map(|(k, v)| v.map(|v| (k.to_string(), num(v)))).collect())
}

fn result_value(made: &Constructed, reversed: bool, inputs: &[Input], params: CValue) -> Result<CValue, BusError> {
    let decl = made.evaluation.decl();
    let output = made.evaluation.output();
    let feature = output.as_feature().filter(|f| MADE.contains(&f.primitive())).and_then(feature_value);
    let feature = feature.ok_or_else(|| internal("an operation gave a feature that no command here makes"))?;
    let params_digest = valued::digest_of(&params).map_err(|e| to_bus_error(&e))?;
    Ok(obj([
        ("algorithm", text(&decl.algorithm().to_string())),
        ("diagnostics", diagnostics_value(&made.diagnostics)),
        ("feature", feature),
        ("inputs", used(decl, inputs)?),
        ("output_digest", text(made.evaluation.output_digest().as_str())),
        ("params", params),
        ("params_digest", text(params_digest.as_str())),
        ("reversed", CValue::Bool(reversed)),
        ("swapped", CValue::Bool(made.swapped)),
    ]))
}

// ------------------------------------------------------------------ the command

/// The places of an ID that is there twice.
fn twice(ids: &[Uuid]) -> Option<(usize, usize)> {
    ids.iter().enumerate().find_map(|(j, id)| ids.iter().take(j).position(|k| k == id).map(|i| (i, j)))
}

/// Refuses what the kernel can do and no command offers ([`runs`]), and the two lines in which a plane
/// along a cylinder cuts it: nothing that a caller could name tells them apart.
fn waits(op: Op, inputs: &[Input], params: &ConstructParams) -> Result<(), BusError> {
    let kinds: Vec<Primitive> = inputs.iter().map(|i| i.feature.primitive()).collect();
    let turned: Vec<Primitive> = kinds.iter().rev().copied().collect();
    let mut rows = rows_for(op, &kinds).iter().chain(rows_for(op, &turned));
    if rows.any(|r| !runs(r)) {
        let names = kinds.iter().map(|k| k.slug()).collect::<Vec<_>>().join(" and a ");
        let why = if kinds.contains(&Primitive::Plane) {
            "a plane nearly square to a cone would give a circle that is too far off"
        } else {
            "a line meets a cone twice, and nothing in the call tells the two points apart"
        };
        return Err(schema(&format!("no command cuts a {names} yet: {why}")));
    }
    let (mut normal, mut axis) = (None, None);
    for i in inputs {
        match i.feature {
            FittedFeature::Plane { n, .. } => normal = Some(n),
            FittedFeature::Cylinder { d, .. } => axis = Some(d),
            _ => {}
        }
    }
    let (Op::Intersect, Some(n), Some(d)) = (op, normal, axis) else { return Ok(()) };
    if params.values().any(|(name, ..)| name == PARAM_BRANCH) {
        return Err(schema("the cut of a plane and a cylinder has one result, and no branch"));
    }
    let (_, along) = plane_axis_angles(n, d).map_err(|e| construct_error(&e))?;
    if along < params.angular_threshold() || along == 0.0 {
        let m = format!("the plane runs along the cylinder, {along:.3e} rad from parallel to its axis, and cuts it in two lines or not at all; a circle or an ellipse needs more than angular_threshold, {:e} rad", params.angular_threshold());
        return Err(BusError::Precondition(PreconditionReason::False, Detail::new(&m)));
    }
    Ok(())
}

/// Refuses a circle that stands for an ellipse which is not nearly one. A plane across a cylinder and
/// a circle on a plane have one threshold in the kernel for two limits: the smallest angle from the
/// case without a result, and the largest tilt that still gives a circle. A caller who raises it for
/// the first must not get a circle from a tilted plane by the second.
fn round_enough(made: &Constructed) -> Result<(), BusError> {
    let circle = made.evaluation.output().as_feature().is_some_and(|f| f.primitive() == Primitive::Circle3);
    match made.diagnostics.angle_to_normal {
        Some(off) if circle && off > SMALLEST_ANGLE => {
            let what = if made.evaluation.decl().algorithm().to_string() == ALG_INTERSECT_PLANE_CYLINDER {
                "from square to the cylinder"
            } else {
                "from parallel to the circle"
            };
            let m = format!("the plane is {off:.3e} rad {what}, so the result is an ellipse, and angular_threshold would make a circle of it; that is allowed up to {SMALLEST_ANGLE:e} rad. An angular_threshold below {off:.3e} gives the ellipse");
            Err(BusError::Precondition(PreconditionReason::False, Detail::new(&m)))
        }
        _ => Ok(()),
    }
}

/// Runs one operation on the state `view`: the event of the new element (REQ-KRN.CONS.OPS.CMD-001 to
/// -004).
pub fn run_construct(
    op: Op,
    view: &dyn StateView,
    call: &CValue,
    namespace: Uuid,
    source: &mut dyn ObservationSource,
) -> Result<TreeEvent, BusError> {
    let CValue::Obj(o) = call else { return Err(schema("parameters must be an object")) };
    let bad_ids = || schema("inputs must be a list of UUIDs");
    let Some(CValue::Arr(ids)) = o.get("inputs") else { return Err(bad_ids()) };
    let id = |v: &CValue| if let CValue::Str(s) = v { Uuid::parse(s).ok() } else { None };
    let ids = ids.iter().map(id).collect::<Option<Vec<Uuid>>>().ok_or_else(bad_ids)?;
    let variant = match o.get(PARAM_VARIANT) {
        None | Some(CValue::Null) => None,
        Some(CValue::Str(s)) => Some(s.as_str()),
        Some(_) => return Err(schema("variant must be a text")),
    };
    let (params, toward, stands) = params_of(op, o)?;
    let tree_error = |e: TreeError| to_bus_error(&e);

    let stage = StageListing::read(&BusView(view), namespace).map_err(tree_error)?.active_stage;
    if let Some((i, j)) = twice(&ids) {
        return Err(schema(&format!("inputs {} and {} are the same element, named twice", i + 1, j + 1)));
    }
    let inputs = ids.iter().map(|id| input(view, id, &stage)).collect::<Result<Vec<_>, _>>()?;
    let mut geometry = Vec::new();
    for i in &inputs {
        geometry.push((kernel_id(&i.element)?, ElementGeom::Feature(i.feature.clone())));
    }
    waits(op, &inputs, &params)?;
    let (made, reversed) =
        construct_toward(op, &geometry, variant, &params, toward).map_err(|e| refusal(op, &inputs, &params, &e))?;
    round_enough(&made)?;
    let value = result_value(&made, reversed, &inputs, stands)?;

    let place = Place::of_call(&BusView(view), o, stage, namespace, source).map_err(tree_error)?;
    place.event(op.command(), value).map_err(tree_error)
}

// ------------------------------------------------------------------ what the events mean

/// The digest and the value that an event of `op` brings. `schema` when the digest is not that of the
/// value, or when the value is not that of this operation ([`shape::check`]).
pub fn value_of(op: Op, body: &CValue) -> Result<(Digest, &CValue), TreeError> {
    let (digest, value) = valued::read(op.command(), body)?;
    shape::check(op, value)?;
    Ok((digest, value))
}

fn translate(op: Op, body: &CValue) -> Result<Vec<TreeEvent>, TreeError> {
    let (_, value) = valued::read(op.command(), body)?;
    valued::tree_events(op.command(), body, &element_type(shape::check(op, value)?))
}

/// Registers the events. Every type of element that they make is one of a fit too:
/// `fid_fit_cmd::register_types` has them.
pub fn register_types(registry: &mut ElementTypeRegistry) -> Result<(), TreeError> {
    registry.register_event(Op::Bisect.command(), |b| translate(Op::Bisect, b))?;
    registry.register_event(Op::Intersect.command(), |b| translate(Op::Intersect, b))?;
    registry.register_event(Op::Midpoint.command(), |b| translate(Op::Midpoint, b))?;
    registry.register_event(Op::Offset.command(), |b| translate(Op::Offset, b))?;
    registry.register_event(Op::Project.command(), |b| translate(Op::Project, b))?;
    registry.register_event(Op::Symmetry.command(), |b| translate(Op::Symmetry, b))?;
    relate::register_types(registry)?;
    centres::register_types(registry)?;
    build::register_types(registry)?;
    nominal::register_types(registry)
}

// ------------------------------------------------------------------ bus

/// The handler of one operation.
pub struct ConstructHandler {
    op: Op,
    namespace: Uuid,
    source: SharedSource,
}

impl fmt::Debug for ConstructHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConstructHandler").field("op", &self.op).finish_non_exhaustive()
    }
}

/// The result of the command: the value without the parameters, which stand in the project.
fn result_of(op: Op, body: &CValue) -> Result<CValue, BusError> {
    let (digest, value) = value_of(op, body).map_err(|e| to_bus_error(&e))?;
    let (CValue::Obj(body), CValue::Obj(value)) = (body, value) else { return Err(internal("not an object")) };
    let mut out = value.clone();
    out.remove("params");
    out.remove("params_digest");
    out.insert("digest".to_string(), text(digest.as_str()));
    out.insert("element".to_string(), body.get("id").cloned().unwrap_or(CValue::Null));
    crate::shape::warn(&mut out);
    Ok(CValue::Obj(out))
}

impl Handler for ConstructHandler {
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
        let mut source = fid_project_cmd::lock_source(&self.source);
        let made = run_construct(self.op, view, params.value(), self.namespace, &mut *source)?;
        let result = result_of(self.op, &made.body)?;
        Ok((vec![Event::new(EventType::new(&made.event_type)?, made.body)], Some(result)))
    }
}

/// Registers every command with its handler, but for those on nominal geometry: these need a host that
/// finds it ([`nominal::register`]).
pub fn register(set: &mut HandlerSet, namespace: Uuid, source: &SharedSource) -> Result<(), BusError> {
    let defs = command_defs().map_err(|e| internal(&format!("construction definitions: {e}")))?;
    for (op, def) in Op::ALL.into_iter().zip(defs) {
        set.register(def, Box::new(ConstructHandler { op, namespace, source: Arc::clone(source) }))?;
    }
    relate::register(set, namespace, source)?;
    centres::register(set, namespace, source)?;
    build::register(set, namespace, source)?;
    infer::register(set, namespace)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use fid_construct::contract::{Agreement, Condition, InputKind, Measure, Mismatch, UndefinedReason};

    /// A result says in words which of its inputs is not proven, and nothing when all of them are.
    #[test]
    fn a_doubt_is_a_warning() {
        let input = |element: &str, says: Option<&str>| {
            let mut i = BTreeMap::from([("element".to_string(), text(element))]);
            i.extend(says.map(|t| (shape::OPTIMUM.to_string(), text(t))));
            CValue::Obj(i)
        };
        let warned = |inputs: Vec<CValue>| {
            let mut out = BTreeMap::from([("inputs".to_string(), CValue::Arr(inputs))]);
            shape::warn(&mut out);
            out.remove("warnings")
        };
        assert_eq!(warned(vec![input("a", None), input("b", None)]), None);
        let Some(CValue::Arr(w)) = warned(vec![input("a", None), input("b", Some(shape::FROM_NOT_PROVEN))]) else {
            panic!()
        };
        let [CValue::Str(says)] = &w[..] else { panic!("{w:?}") };
        assert!(says.starts_with("the input b is made from a feature that is not proven"), "{says}");
    }

    /// REQ-005: whose fault a refusal is.
    #[test]
    fn each_error_has_its_class() {
        let close = Condition::check(Measure::Angle, 1e-9, 1e-6).unwrap_err();
        let apart = Mismatch::check(Agreement::Parallel, 1e-3, 1e-6).unwrap_err();
        let (point, plane) = (InputKind::Feature(Primitive::Point), InputKind::Feature(Primitive::Plane));
        let of = |error: ConstructError| OpsError::Construct { error, gap: Some(0.5) };
        for (e, class) in [
            (OpsError::UnsupportedPair { op: Op::Bisect, kinds: vec![point] }, "schema"),
            (of(ConstructError::InputCount { expected: 2, got: 1 }), "schema"),
            (of(ConstructError::InvalidParams { field: "x" }), "schema"),
            (of(ConstructError::MissingParam { name: "x" }), "schema"),
            (of(ConstructError::WrongInputKind { index: 0, expected: point, got: plane }), "schema"),
            (of(ConstructError::Undefined { reason: UndefinedReason::Parallel }), "false"),
            (of(close), "false"),
            (of(apart), "false"),
            (of(ConstructError::InvalidDecl { field: "x" }), "handler_failed"),
            (of(ConstructError::InvalidFeature { index: None, code: "x" }), "handler_failed"),
        ] {
            let b = ops_error(&e);
            assert_eq!(b.reason(), class, "{e}");
            assert_eq!(b.detail().as_untrusted_str(), e.to_string());
        }
    }

    /// Two algorithms of one operation may not mean different things by one name.
    #[test]
    fn a_name_means_one_thing_in_an_operation() {
        for r in SUPPORT {
            for p in r.params {
                let of_op = named_params(r.op).into_iter().find(|q| q.name == p.name).unwrap();
                assert_eq!((of_op.kind, of_op.choices), (p.kind, p.choices), "{}", r.algorithm);
            }
        }
        assert_eq!(EVENTS[..6], Op::ALL.map(Op::command));
        assert_eq!(EVENTS[6..8], [relate::RELATE, centres::FIT_CENTRES]);
        assert_eq!(EVENTS[8..17], build::COMMANDS.map(|c| c.1));
        assert_eq!(EVENTS[17..], [nominal::SAMPLE, nominal::EXTRACT]);
        assert!(Op::ALL.into_iter().all(|op| op_of_event(op.command()) == Some(op)) && op_of_event("x").is_none());
    }
}
