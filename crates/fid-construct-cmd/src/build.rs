//! Features by definition as commands: `construct.build_point@1`, `build_line`, `build_plane`,
//! `build_circle` and `build_sphere`, such as a line through two points or a sphere around a point. Spec
//! node `KRN.CONS.ELEM.PRIM` (CONSTITUTION C1, C3, §8 no panics).
//!
//! The computation is `fid_construct::elem_prim`. [`BUILDS`] has a row for each variant that a project
//! has features for. What waits: the apex of a cone and the axis of a cylinder, a cone or a slot, until
//! a command makes one. `along_axis` is not offered, because it counts from the stored point of a line,
//! which says nothing to a caller; `construct.offset_element@1` moves a point that the caller names.
//!
//! The value has the members of a constructed feature that `fid_construct_cmd::shape` describes, without
//! `diagnostics`, `reversed` and `swapped`. In `params` a threshold that the variant does not read is
//! null, and `values` has the numbers of the call.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use fid_bus::error::{BusError, Detail, PreconditionReason};
use fid_bus::handler::{Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::CValue;
use fid_construct::contract::{
    run, CommandRow, ConstructAlgorithmId, ConstructError, ConstructParams, Construction, ElementGeom, ElementId,
    QuantityKind, UndefinedReason,
};
use fid_construct::elem_prim::{self as prim, command_rows, PARAM_RADIUS, PARAM_X, PARAM_Y, PARAM_Z};
use fid_construct::rel::{Relate, RelationRow};
use fid_fit::contract::Primitive;
use fid_fit_cmd::defs::{described, digest as digest_schema, id, length, limited, object, saying, strs};
use fid_fit_cmd::shape::{digest, exactly, feature_value, number, text as text_of};
use fid_fit_cmd::{element_type, num, obj, text};
use fid_geo_cmd::valued::{self, Place};
use fid_project::{ElementTypeRegistry, ObservationSource, StageListing, TreeError, TreeEvent, Uuid};
use fid_project_cmd::tree::to_bus_error;
use fid_project_cmd::{BusView, SharedSource};
use fid_registry::{CommandDef, DefError};
use fid_types::Digest;

use crate::defs::{angular_threshold, choices, feature_input, feature_schema, name_schema, LIFECYCLE_SINCE};
use crate::{construct_error, input, internal, kernel_id, schema, used, Input, DISTANCE_THRESHOLD, SMALLEST_ANGLE};

/// The distance threshold of a call that names none, in metres, where it is the smallest distance that
/// decides a direction: between two points, or of a point from a line through two others. At 0.1 mm,
/// 1 um of noise in a point turns the result by about 0.01 rad.
pub const SMALLEST_DISTANCE: f64 = 1e-4;

/// Which of the two thresholds a variant reads, with the values of a call that names none.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Limits {
    /// Neither.
    None,
    /// The smallest distance.
    Distance,
    /// Both: for two lines that meet or are parallel.
    Both,
}

/// One way to make a feature.
#[derive(Debug, Clone, Copy)]
pub struct Build {
    /// What it makes.
    pub makes: Primitive,
    pub variant: &'static str,
    /// What goes in, in the order of the call.
    pub inputs: &'static [&'static [Primitive]],
    /// The lengths that the call has to name.
    pub lengths: &'static [&'static str],
    pub limits: Limits,
    /// What it does, for a reader.
    pub says: &'static str,
}

const POINT: &[Primitive] = &[Primitive::Point];
const LINE: &[Primitive] = &[Primitive::Line3];
const PLANE: &[Primitive] = &[Primitive::Plane];
const DIRECTED: &[Primitive] = &[Primitive::Line3, Primitive::Plane];
const CENTRED: &[Primitive] = &[Primitive::Circle3, Primitive::Sphere, Primitive::Ellipse];

macro_rules! builds {
    ($($makes:ident $variant:literal [$($input:ident),*] [$($length:ident),*] $limits:ident $says:literal;)+) => {
        [$(Build {
            makes: Primitive::$makes,
            variant: $variant,
            inputs: &[$($input),*],
            lengths: &[$($length),*],
            limits: Limits::$limits,
            says: $says,
        }),+]
    };
}

/// Every variant that is offered, by command and name.
pub const BUILDS: [Build; 13] = builds! {
    Point "centre_of" [CENTRED] [] None "the centre of a feature";
    Point "coords" [] [PARAM_X, PARAM_Y, PARAM_Z] None "a point at `x`, `y` and `z`";
    Line3 "normal_through" [PLANE, POINT] [] None "square to a plane, through a point";
    Line3 "point_direction" [POINT, DIRECTED] [] None "through a point, along a line or the normal of a plane";
    Line3 "two_points" [POINT, POINT] [] Distance "through two points";
    Plane "line_point" [LINE, POINT] [] Distance "through a line and a point";
    Plane "point_normal" [POINT, LINE] [] None "through a point, square to a line";
    Plane "three_points" [POINT, POINT, POINT] [] Distance "through three points";
    Plane "two_lines" [LINE, LINE] [] Both "through two lines that meet or are parallel";
    Circle3 "centre_axis_radius" [POINT, LINE] [PARAM_RADIUS] None "around a point and square to a line, with `radius`";
    Circle3 "three_points" [POINT, POINT, POINT] [] Distance "through three points";
    Sphere "centre_radius" [POINT] [PARAM_RADIUS] None "around a point, with `radius`";
    Sphere "four_points" [POINT, POINT, POINT, POINT] [] Distance "through four points";
};

/// What the commands make, in the order of the kernel's rows, with the commands, which are also the
/// types of their events.
pub const COMMANDS: [(Primitive, &str); 5] = [
    (Primitive::Point, prim::CMD_BUILD_POINT),
    (Primitive::Line3, prim::CMD_BUILD_LINE),
    (Primitive::Plane, prim::CMD_BUILD_PLANE),
    (Primitive::Circle3, prim::CMD_BUILD_CIRCLE),
    (Primitive::Sphere, prim::CMD_BUILD_SPHERE),
];

/// What the command of this event type makes.
pub fn made_by(event_type: &str) -> Option<Primitive> {
    COMMANDS.iter().find(|c| c.1 == event_type).map(|c| c.0)
}

fn command_of(makes: Primitive) -> &'static str {
    COMMANDS.iter().find(|c| c.0 == makes).map_or("", |c| c.1)
}

fn builds(makes: Primitive) -> impl Iterator<Item = &'static Build> {
    BUILDS.iter().filter(move |b| b.makes == makes)
}

impl Build {
    /// The thresholds of a call that names none: the one for an angle and the one for a distance.
    pub const fn defaults(&self) -> (Option<f64>, Option<f64>) {
        match self.limits {
            Limits::None => (None, None),
            Limits::Distance => (None, Some(SMALLEST_DISTANCE)),
            Limits::Both => (Some(SMALLEST_ANGLE), Some(DISTANCE_THRESHOLD)),
        }
    }

    /// The algorithm on these elements.
    fn construction(&self, ids: &[ElementId]) -> Result<Box<dyn Construction>, BusError> {
        let made: Result<Box<dyn Construction>, ConstructError> = match (self.makes, self.variant, ids) {
            (Primitive::Point, "centre_of", [a]) => prim::PointCentreOf::new(*a).map(|c| Box::new(c) as _),
            (Primitive::Point, "coords", []) => prim::PointCoords::new().map(|c| Box::new(c) as _),
            (Primitive::Line3, "normal_through", [a, b]) => {
                prim::LineNormalThrough::new(*a, *b).map(|c| Box::new(c) as _)
            }
            (Primitive::Line3, "point_direction", [a, b]) => {
                prim::LinePointDirection::new(*a, *b).map(|c| Box::new(c) as _)
            }
            (Primitive::Line3, "two_points", [a, b]) => prim::LineTwoPoints::new(*a, *b).map(|c| Box::new(c) as _),
            (Primitive::Plane, "line_point", [a, b]) => prim::PlaneLinePoint::new(*a, *b).map(|c| Box::new(c) as _),
            (Primitive::Plane, "point_normal", [a, b]) => prim::PlanePointNormal::new(*a, *b).map(|c| Box::new(c) as _),
            (Primitive::Plane, "three_points", [a, b, c]) => {
                prim::PlaneThreePoints::new(*a, *b, *c).map(|c| Box::new(c) as _)
            }
            (Primitive::Plane, "two_lines", [a, b]) => prim::PlaneTwoLines::new(*a, *b).map(|c| Box::new(c) as _),
            (Primitive::Circle3, "centre_axis_radius", [a, b]) => {
                prim::CircleCentreAxisRadius::new(*a, *b).map(|c| Box::new(c) as _)
            }
            (Primitive::Circle3, "three_points", [a, b, c]) => {
                prim::CircleThreePoints::new(*a, *b, *c).map(|c| Box::new(c) as _)
            }
            (Primitive::Sphere, "centre_radius", [a]) => prim::SphereCentreRadius::new(*a).map(|c| Box::new(c) as _),
            (Primitive::Sphere, "four_points", [a, b, c, d]) => {
                prim::SphereFourPoints::new(*a, *b, *c, *d).map(|c| Box::new(c) as _)
            }
            _ => return Err(internal("a variant without an algorithm")),
        };
        made.map_err(|e| construct_error(&e))
    }
}

// ------------------------------------------------------------------ the command

type Members = BTreeMap<String, CValue>;

/// The number at `key` of the call, if it names one.
fn number_of(o: &Members, key: &str) -> Result<Option<f64>, BusError> {
    match o.get(key) {
        None | Some(CValue::Null) => Ok(None),
        Some(CValue::Num(x)) => Ok(Some(*x)),
        Some(_) => Err(schema(&format!("{key} must be a number"))),
    }
}

/// The thresholds and lengths of the call, and the same as they stand in the value. What the variant
/// does not read is refused: the caller expects something of it.
fn params_of(build: &Build, o: &Members) -> Result<(ConstructParams, CValue), BusError> {
    let variant = build.variant;
    let (angle, distance) = build.defaults();
    let limit = |key: &str, default: Option<f64>| match (number_of(o, key)?, default) {
        (Some(_), None) => Err(schema(&format!("{variant} does not read {key}"))),
        (given, default) => Ok(given.or(default)),
    };
    let (angle, distance) = (limit("angular_threshold", angle)?, limit("distance_threshold", distance)?);
    let invalid = |e: ConstructError| construct_error(&e);
    let mut params = ConstructParams::new(angle.unwrap_or(0.0), distance.unwrap_or(0.0)).map_err(invalid)?;
    let mut values = Members::new();
    for key in [PARAM_RADIUS, PARAM_X, PARAM_Y, PARAM_Z] {
        match (number_of(o, key)?, build.lengths.contains(&key)) {
            (None, false) => {}
            (Some(_), false) => return Err(schema(&format!("{variant} does not read {key}"))),
            (None, true) => return Err(schema(&format!("{variant} needs {key}"))),
            (Some(x), true) => {
                params = params.with(key, QuantityKind::Length, x).map_err(invalid)?;
                values.insert(key.to_string(), num(x));
            }
        }
    }
    let or_null = |x: Option<f64>| x.map_or(CValue::Null, num);
    let stands = obj([
        ("angular_threshold", or_null(angle)),
        ("distance_threshold", or_null(distance)),
        ("values", CValue::Obj(values)),
    ]);
    Ok((params, stands))
}

/// The features of the call, which have to be those of the variant in its order.
fn features(build: &Build, view: &dyn StateView, o: &Members, stage: &Uuid) -> Result<Vec<Input>, BusError> {
    let (variant, wanted) = (build.variant, build.inputs.len());
    let count = || schema(&format!("inputs of {variant} must be a list of {wanted} UUIDs"));
    let ids = match o.get("inputs") {
        None | Some(CValue::Null) if wanted == 0 => &[][..],
        Some(CValue::Arr(ids)) if ids.len() == wanted => ids.as_slice(),
        _ => return Err(count()),
    };
    let mut out = Vec::new();
    for (i, (v, kinds)) in ids.iter().zip(build.inputs).enumerate() {
        let CValue::Str(s) = v else { return Err(count()) };
        let one = input(view, &Uuid::parse(s).map_err(|_| count())?, stage)?;
        let got = one.feature.primitive();
        if !kinds.contains(&got) {
            let names: Vec<&str> = kinds.iter().map(|k| k.slug()).collect();
            let hint = if *kinds == POINT && CENTRED.contains(&got) {
                "; construct.build_point@1 with centre_of makes a point of its centre"
            } else {
                ""
            };
            return Err(schema(&format!(
                "feature {} of {variant} must be a {}, not a {}{hint}",
                i + 1,
                names.join(" or a "),
                got.slug()
            )));
        }
        out.push(one);
    }
    Ok(out)
}

/// Why there is no feature. Two lines that do not meet are told how far they pass each other.
fn refusal(geometry: &[ElementGeom<'_>], ids: &[ElementId], allowed: f64, e: &ConstructError) -> BusError {
    let apart = || {
        let (ConstructError::Undefined { reason: UndefinedReason::Skew }, [a, b]) = (e, ids) else { return None };
        let relate = Relate::new(RelationRow::find("line_line_distance")?, *a, *b).ok()?;
        let made = run(&relate, geometry, &ConstructParams::new(0.0, 0.0).ok()?).ok()?;
        made.output().as_value().map(|v| v.value())
    };
    apart().map_or_else(
        || construct_error(e),
        |apart| {
            let m = format!(
                "{e}: the lines pass each other at a distance of {apart:.3e} m, and distance_threshold allows {allowed:e} m"
            );
            BusError::Precondition(PreconditionReason::False, Detail::new(&m))
        },
    )
}

/// Makes a feature on the state `view`: the event of the new element (REQ-KRN.CONS.ELEM.PRIM-001 to
/// -005).
pub fn run_build(
    makes: Primitive,
    view: &dyn StateView,
    call: &CValue,
    namespace: Uuid,
    source: &mut dyn ObservationSource,
) -> Result<TreeEvent, BusError> {
    let CValue::Obj(o) = call else { return Err(schema("parameters must be an object")) };
    let Some(CValue::Str(variant)) = o.get("variant") else { return Err(schema("variant must be a text")) };
    let build = builds(makes).find(|b| b.variant == variant);
    let build = build.ok_or_else(|| schema("variant is not one of the variants"))?;
    let (params, stands) = params_of(build, o)?;
    let tree_error = |e: TreeError| to_bus_error(&e);

    let stage = StageListing::read(&BusView(view), namespace).map_err(tree_error)?.active_stage;
    let inputs = features(build, view, o, &stage)?;
    let ids = inputs.iter().map(|i| kernel_id(&i.element)).collect::<Result<Vec<_>, _>>()?;
    let geometry: Vec<ElementGeom<'_>> = inputs.iter().map(|i| ElementGeom::Feature(i.feature.clone())).collect();
    let construction = build.construction(&ids)?;
    let made = run(construction.as_ref(), &geometry, &params)
        .map_err(|e| refusal(&geometry, &ids, params.distance_threshold(), &e))?;
    let feature = made.output().as_feature().filter(|f| f.primitive() == makes).and_then(feature_value);

    let params_digest = valued::digest_of(&stands).map_err(tree_error)?;
    let value = obj([
        ("algorithm", text(&made.decl().algorithm().to_string())),
        ("feature", feature.ok_or_else(|| internal("a build gave another feature than its command makes"))?),
        ("inputs", used(made.decl(), &inputs)?),
        ("output_digest", text(made.output_digest().as_str())),
        ("params", stands),
        ("params_digest", text(params_digest.as_str())),
    ]);
    let place = Place::of_call(&BusView(view), o, stage, namespace, source).map_err(tree_error)?;
    place.event(command_of(makes), value).map_err(tree_error)
}

// ------------------------------------------------------------------ what the event means

fn wrong(m: &str) -> TreeError {
    TreeError::Schema(format!("the value of the built feature: {m}"))
}

/// Whether `value` is one that the command of `makes` can give for the variant of its algorithm. The
/// feature is not computed again, because the values of the inputs are not here.
pub fn check(makes: Primitive, value: &CValue) -> Result<(), TreeError> {
    let o =
        exactly(Some(value), "it", &["algorithm", "feature", "inputs", "output_digest", "params", "params_digest"])?;
    let algorithm = text_of(o, "algorithm")?;
    let command = command_of(makes).trim_end_matches("@1");
    let build = builds(makes).find(|b| algorithm == format!("{command}.{}@1.0.0", b.variant));
    let build = build.ok_or_else(|| wrong("the algorithm is not one of this command that this version knows"))?;
    crate::shape::exact_feature(o, &[makes])?;
    let Some(CValue::Arr(inputs)) = o.get("inputs") else { return Err(wrong("inputs is not a list")) };
    crate::shape::check_inputs(inputs)?;
    if inputs.len() != build.inputs.len() {
        return Err(wrong(&format!("{} does not have {} inputs", build.variant, inputs.len())));
    }

    let stands = o.get("params");
    let params = exactly(stands, "params", &["angular_threshold", "distance_threshold", "values"])?;
    let (angle, distance) = build.defaults();
    for (key, read) in [("angular_threshold", angle.is_some()), ("distance_threshold", distance.is_some())] {
        let good = if read {
            let x = number(params, key)?;
            if key == "angular_threshold" { ConstructParams::new(x, 0.0) } else { ConstructParams::new(0.0, x) }.is_ok()
        } else {
            params.get(key) == Some(&CValue::Null)
        };
        if !good {
            return Err(wrong(&format!("{key} is out of range, or {} does not read it", build.variant)));
        }
    }
    let values = exactly(params.get("values"), "values", build.lengths)?;
    for key in build.lengths {
        if number(values, key)? <= 0.0 && *key == PARAM_RADIUS {
            return Err(wrong("the radius is not positive"));
        }
    }
    if digest(o, "params_digest")? != valued::digest_of(stands.unwrap_or(&CValue::Null))? {
        return Err(wrong("params_digest is not the digest of params"));
    }
    Ok(())
}

/// The digest and the value that an event of the command of `makes` brings; `schema` when either is not
/// right.
pub fn value_of(makes: Primitive, body: &CValue) -> Result<(Digest, &CValue), TreeError> {
    let (digest, value) = valued::read(command_of(makes), body)?;
    check(makes, value)?;
    Ok((digest, value))
}

fn translate(makes: Primitive, body: &CValue) -> Result<Vec<TreeEvent>, TreeError> {
    value_of(makes, body)?;
    valued::tree_events(command_of(makes), body, &element_type(makes))
}

pub(crate) fn register_types(registry: &mut ElementTypeRegistry) -> Result<(), TreeError> {
    registry.register_event(prim::CMD_BUILD_POINT, |b| translate(Primitive::Point, b))?;
    registry.register_event(prim::CMD_BUILD_LINE, |b| translate(Primitive::Line3, b))?;
    registry.register_event(prim::CMD_BUILD_PLANE, |b| translate(Primitive::Plane, b))?;
    registry.register_event(prim::CMD_BUILD_CIRCLE, |b| translate(Primitive::Circle3, b))?;
    registry.register_event(prim::CMD_BUILD_SPHERE, |b| translate(Primitive::Sphere, b))
}

// ------------------------------------------------------------------ bus

/// The handler of one of the five commands.
pub struct BuildHandler {
    makes: Primitive,
    namespace: Uuid,
    source: SharedSource,
}

impl fmt::Debug for BuildHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BuildHandler").field("makes", &self.makes).finish_non_exhaustive()
    }
}

/// The result of the command: the value without the parameters, which stand in the project.
fn result_of(makes: Primitive, body: &CValue) -> Result<CValue, BusError> {
    let (digest, value) = value_of(makes, body).map_err(|e| to_bus_error(&e))?;
    let (CValue::Obj(body), CValue::Obj(value)) = (body, value) else { return Err(internal("not an object")) };
    let mut out = value.clone();
    out.remove("params");
    out.remove("params_digest");
    out.insert("digest".to_string(), text(digest.as_str()));
    out.insert("element".to_string(), body.get("id").cloned().unwrap_or(CValue::Null));
    Ok(CValue::Obj(out))
}

impl Handler for BuildHandler {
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
        let made = run_build(self.makes, view, params.value(), self.namespace, &mut *source)?;
        let result = result_of(self.makes, &made.body)?;
        Ok((vec![Event::new(EventType::new(&made.event_type)?, made.body)], Some(result)))
    }
}

/// Registers the commands with their handlers.
pub(crate) fn register(set: &mut HandlerSet, namespace: Uuid, source: &SharedSource) -> Result<(), BusError> {
    let defs = command_defs().map_err(|e| internal(&format!("definitions of the builds: {e}")))?;
    for ((makes, _), def) in COMMANDS.into_iter().zip(defs) {
        set.register(def, Box::new(BuildHandler { makes, namespace, source: Arc::clone(source) }))?;
    }
    Ok(())
}

// ------------------------------------------------------------------ the definitions

/// What goes in, as a caller reads it: `two_points: point + point`.
fn recipes(makes: Primitive) -> String {
    let side = |kinds: &&[Primitive]| kinds.iter().map(|k| k.slug()).collect::<Vec<_>>().join(" or ");
    let one = |b: &Build| {
        let what: Vec<String> = b.inputs.iter().map(side).collect();
        format!("{}: {}", b.variant, if what.is_empty() { "nothing".to_string() } else { what.join(" + ") })
    };
    builds(makes).map(one).collect::<Vec<_>>().join("; ")
}

/// The words of a command: its title, and what it says of itself.
fn words(makes: Primitive) -> (&'static str, &'static str) {
    match makes {
        Primitive::Point => ("Build a point", "Makes a point by its coordinates, or at the centre of a feature."),
        Primitive::Line3 => ("Build a line", "Makes the line that points and directions of other features define."),
        Primitive::Plane => ("Build a plane", "Makes the plane that points, lines and directions define."),
        Primitive::Circle3 => {
            ("Build a circle", "Makes the circle through three points, or one around a point with a radius.")
        }
        _ => ("Build a sphere", "Makes the sphere through four points, or one around a point with a radius."),
    }
}

fn params_schema(makes: Primitive) -> CValue {
    let rows = || builds(makes);
    let least = rows().map(|b| b.inputs.len()).min().unwrap_or(0);
    let most = rows().map(|b| b.inputs.len()).max().unwrap_or(0);
    let variants: Vec<&str> = rows().map(|b| b.variant).collect();
    let says = rows().map(|b| format!("`{}`: {}", b.variant, b.says)).collect::<Vec<_>>().join("; ");
    let inputs = format!(
        "The features in the order of the variant, each with a current value in the active stage. {}.",
        recipes(makes)
    );
    let mut p = vec![
        ("id", id("Imported ID of the new feature, kept unchanged; omit it to get a new UUIDv7.")),
        (
            "inputs",
            obj([
                ("type", text("array")),
                ("items", feature_input()),
                ("minItems", CValue::Num(least as f64)),
                ("maxItems", CValue::Num(most as f64)),
                ("description", text(&inputs)),
            ]),
        ),
        ("name", name_schema()),
        ("parent", id("Parent group UUID; the root group if omitted.")),
        ("variant", choices(&variants, &format!("How it is made. {says}."))),
    ];
    if rows().any(|b| b.limits == Limits::Distance) {
        let mut d = format!("The smallest distance that may decide the result: between two points, or of a point from the line or the plane through the others. {SMALLEST_DISTANCE:e} m if omitted, where 1 um of noise turns the result by about 0.01 rad. Below it, the call is refused; name less for small features.");
        if rows().any(|b| b.limits == Limits::Both) {
            d.push_str(&format!(" For `two_lines` it is the largest distance at which two lines may pass each other, and the smallest distance of parallel ones; {DISTANCE_THRESHOLD:e} m if omitted. Fitted lines hardly ever meet, so name what you accept."));
        }
        p.push(("distance_threshold", saying(length(), &d)));
    }
    if rows().any(|b| b.limits == Limits::Both) {
        let d = format!("Only for `two_lines`: up to this angle the lines count as parallel, and the plane then holds the first line and the stored point of the second. {SMALLEST_ANGLE:e} rad if omitted.");
        p.push(("angular_threshold", saying(angular_threshold(), &d)));
    }
    for (key, d) in [
        (PARAM_RADIUS, "Radius, greater than 0."),
        (PARAM_X, "Coordinate along x."),
        (PARAM_Y, "Coordinate along y."),
        (PARAM_Z, "Coordinate along z."),
    ] {
        let with: Vec<&str> = rows().filter(|b| b.lengths.contains(&key)).map(|b| b.variant).collect();
        if !with.is_empty() {
            let d = format!("{d} Needed for `{}`, refused for anything else.", with.join("`, `"));
            p.push((key, saying(limited(length()), &d)));
        }
    }
    let required: &[&str] = if least == 0 { &["name", "variant"] } else { &["inputs", "name", "variant"] };
    object(required, p)
}

fn result_schema(makes: Primitive) -> CValue {
    let input = object(
        &["digest", "element", "role"],
        vec![
            ("digest", digest_schema("The digest of the value that was used.")),
            ("element", id("The feature.")),
            ("role", described("string", "What it was to the algorithm.")),
        ],
    );
    let members = vec![
        ("algorithm", described("string", "The algorithm ID.")),
        ("digest", digest_schema("The digest of the stored value, parameters included.")),
        ("element", id("The new feature's ID.")),
        ("feature", feature_schema(&[makes])),
        (
            "inputs",
            obj([
                ("type", text("array")),
                ("items", input),
                ("description", text("The features in the order of the call.")),
            ]),
        ),
        ("output_digest", digest_schema("The digest of the exact result of the kernel.")),
    ];
    let required: Vec<&str> = members.iter().map(|(k, _)| *k).collect();
    object(&required, members)
}

fn def(makes: Primitive, row: &CommandRow) -> Result<CommandDef, DefError> {
    let (title, description) = words(makes);
    let offered = |a: &&ConstructAlgorithmId| builds(makes).any(|b| b.variant == a.variant());
    let algorithms: Vec<String> = row.algorithms().iter().filter(offered).map(ToString::to_string).collect();
    let algorithms: Vec<&str> = algorithms.iter().map(String::as_str).collect();
    CommandDef::from_value(obj([
        ("id", text(row.command().name())),
        ("major", CValue::Num(f64::from(row.command().major()))),
        ("title", text(title)),
        ("description", text(description)),
        ("params_schema", params_schema(makes)),
        ("result_schema", result_schema(makes)),
        ("side_effect", text(row.side_effect().as_str())),
        ("mcp_projection", text("exposed")),
        ("determinism", text(row.determinism().as_str())),
        ("idempotency", text("none")),
        ("fs_effect", text("none")),
        ("undo", text("head_move")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", strs(&[command_of(makes)])),
        ("algorithms", strs(&algorithms)),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}

/// The definitions of the five commands, in the order of [`COMMANDS`].
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let rows = command_rows().map_err(|e| DefError::BadAlgorithm(format!("{e:?}")))?;
    COMMANDS.iter().zip(&rows).map(|((makes, _), row)| def(*makes, row)).collect()
}
