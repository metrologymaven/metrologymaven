//! `construct.relate_elements@1` (W2, D0): the distance or the angle between two features of the
//! project, as an element with a value. Spec node `KRN.CONS.REL.CMD`.
//!
//! The kernel ([`fid_construct::rel`]) has the numbers and the table of the variants. The command finds
//! the features in the active stage, as the construction commands do, and journals one event with the
//! name of the command, whose value has these members:
//!
//! | member | what |
//! |---|---|
//! | `algorithm` | the algorithm ID, `construct.relate.point_plane@1.0.0` |
//! | `length` or `angle` | the value, in metres or radians |
//! | `inputs` | for each input the element, the digest of its value, and its role |
//! | `params`, `params_digest` | `angular_threshold`, the default too, and `toward` or null, and the digest of both |
//! | `diagnostics` | what was measured beside it (`fid_construct::rel::RelationDiagnostics`), each one only where it is measured |
//! | `target` | null, or the nominal and the two deviations from it, each one null or the text of the caller, such as `12.500 mm` |
//! | `output_digest` | the digest of the exact value |
//!
//! Whether the value lies within the deviations is not said here: that takes the uncertainty (`UNC`).

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::f64::consts::FRAC_PI_2;
use std::fmt;
use std::ops::RangeInclusive;
use std::sync::Arc;

use fid_bus::error::{BusError, Detail, PreconditionReason};
use fid_bus::handler::{Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::CValue;
use fid_construct::contract::{
    run, ConstructAlgorithmId, ConstructError, ConstructParams, ConstructedElement, Construction, ElementGeom, Inputs,
    QuantityKind, UndefinedReason,
};
use fid_construct::ops_table::PARAM_TOWARD;
use fid_construct::rel::{
    toward_params, Limit, Relate, Relation, RelationDiagnostics, RelationRow, Sign, MOST_TILT, RELATIONS,
};
use fid_fit::contract::Primitive;
use fid_fit_cmd::defs::{described, digest as digest_schema, id, length, object, ratio, saying, strs, three};
use fid_fit_cmd::shape::{digest, number, text as text_of, Members};
use fid_fit_cmd::{num, nums, obj, text};
use fid_geo_cmd::valued::{self, Place};
use fid_geo_frame::units::{to_si, AngleUnit, LengthUnit, Unit};
use fid_num::kdec::{cmp_dec, Decimal, KdecError};
use fid_project::{ElementTypeDef, ElementTypeRegistry, ObservationSource, StageListing, TreeError, TreeEvent, Uuid};
use fid_project_cmd::tree::to_bus_error;
use fid_project_cmd::{BusView, SharedSource};
use fid_registry::{CommandDef, DefError};
use fid_types::Digest;

use crate::build::way_out;
use crate::defs::{angle, angular_threshold, choices, feature_input, name_schema, LIFECYCLE_SINCE};
use crate::{construct_error, input, internal, schema, toward_of, used, ANGULAR_THRESHOLD, IN_SPACE, SMALLEST_ANGLE};

/// The command, and the type of its event.
pub const RELATE: &str = "construct.relate_elements@1";
const COMMAND: &str = "construct.relate_elements";
/// What an entity of the state view is called that holds the value of a relationship.
pub const RELATION_VALUE_KIND: &str = "value.relation";
/// The types of the elements, by what is measured.
pub const RELATION_TYPES: [&str; 2] = ["relation.angle", "relation.length"];

const PARAM_NOMINAL: &str = "nominal";
const PARAM_LOWER: &str = "lower_deviation";
const PARAM_UPPER: &str = "upper_deviation";
/// Longest number that a caller may name.
const MAX_NUMBER: usize = 40;
/// Every angle between lines and planes without a sense.
const ANGLES: RangeInclusive<f64> = 0.0..=FRAC_PI_2;

/// The variants that a project can have features for.
pub fn offered() -> impl Iterator<Item = &'static RelationRow> {
    let there = |kinds: &[Primitive]| kinds.iter().any(|k| IN_SPACE.contains(k));
    RELATIONS.iter().filter(move |r| there(r.first) && there(r.second))
}

/// The angular threshold of a call that names none. For the distance of two lines it is the smallest
/// angle between them, for the distance of parallel things the largest.
pub fn angular_default(row: &RelationRow) -> f64 {
    if row.relation == Relation::LineLineDistance {
        SMALLEST_ANGLE
    } else {
        ANGULAR_THRESHOLD
    }
}

fn quantity(kind: QuantityKind) -> &'static str {
    if kind == QuantityKind::Angle {
        "angle"
    } else {
        "length"
    }
}

// ------------------------------------------------------------------ nominal and deviations

/// A number and its unit as a caller writes them: `12.500 mm` or `12.500mm`.
struct Authored<'s> {
    number: &'s str,
    unit: Unit,
    value: Decimal,
}

/// The units of `kind`, as a refusal lists them.
fn units(kind: QuantityKind) -> String {
    let symbols: Vec<&str> = if kind == QuantityKind::Angle {
        AngleUnit::ALL.map(AngleUnit::symbol).to_vec()
    } else {
        LengthUnit::ALL.map(LengthUnit::symbol).to_vec()
    };
    symbols.join(", ")
}

/// Reads the text `s` that stands at `key`, or says what is wrong with it.
fn authored<'s>(key: &str, s: &'s str, kind: QuantityKind) -> Result<Authored<'s>, String> {
    let end = s.find(|c: char| !(c.is_ascii_digit() || matches!(c, '+' | '-' | '.'))).unwrap_or(s.len());
    let (number, unit) = s.split_at_checked(end).unwrap_or((s, ""));
    let unit = match Unit::from_symbol(unit.strip_prefix(' ').unwrap_or(unit)) {
        Some(unit) if matches!(unit, Unit::Angle(_)) == (kind == QuantityKind::Angle) => unit,
        _ => {
            return Err(format!(
                "{key} must be a decimal number without an exponent and a unit of {}, one of {}; such as 12.500 {}",
                quantity(kind),
                units(kind),
                if kind == QuantityKind::Angle { "deg" } else { "mm" }
            ));
        }
    };
    let value = Decimal::parse(number).map_err(|e| match KdecError::of(&e) {
        Some(KdecError::TooManyDigits | KdecError::CoefficientOverflow) => format!("{key} has more than 38 digits"),
        _ => format!("{key} is not a decimal number such as 12.500"),
    })?;
    if number.len() > MAX_NUMBER {
        return Err(format!("the number of {key} has more than {MAX_NUMBER} characters"));
    }
    Ok(Authored { number, unit, value })
}

impl Authored<'_> {
    /// In metres or radians, rounded once.
    fn si(&self) -> Result<f64, String> {
        to_si(self.number, self.unit).map_err(|_| "a number is out of range".to_string())
    }

    /// Exactly if both have one unit, and else after rounding once to metres or radians.
    fn compare(&self, other: &Authored<'_>) -> Result<Ordering, String> {
        if self.unit == other.unit {
            return Ok(cmp_dec(&self.value, &other.value));
        }
        self.si()?.partial_cmp(&other.si()?).ok_or_else(|| "a number is out of range".to_string())
    }
}

/// What is wrong with the nominal and the deviations as they stand in a value, if anything. The same
/// check for a call and for a replay.
fn check_target(target: &Members, row: &RelationRow) -> Result<(), String> {
    let keys = [PARAM_LOWER, PARAM_NOMINAL, PARAM_UPPER];
    if target.len() != keys.len() || !keys.iter().all(|k| target.contains_key(*k)) {
        return Err(format!("target must have exactly the keys {}", keys.join(", ")));
    }
    let given = |key: &str| match target.get(key) {
        Some(CValue::Null) if key != PARAM_NOMINAL => Ok(None),
        Some(CValue::Str(s)) => authored(key, s, row.output).map(Some),
        _ => Err(format!("{key} must be a text")),
    };
    if let Some(nominal) = given(PARAM_NOMINAL)? {
        let nominal = nominal.si()?;
        if row.output == QuantityKind::Angle && !ANGLES.contains(&nominal) {
            return Err("the nominal must be an angle from 0 to 90 deg, as the value is".to_string());
        }
        if row.sign == Sign::Unsigned && nominal < 0.0 {
            return Err(format!("the nominal is negative, and {} never is", row.variant));
        }
    }
    if let (Some(lower), Some(upper)) = (given(PARAM_LOWER)?, given(PARAM_UPPER)?) {
        if lower.compare(&upper)? != Ordering::Less {
            return Err(
                "the lower deviation must be less than the upper one; a deviation below the nominal has a minus sign"
                    .to_string(),
            );
        }
    }
    Ok(())
}

/// The nominal and the deviations of a call, as they stand in the value.
fn target_of(o: &BTreeMap<String, CValue>, row: &RelationRow) -> Result<CValue, BusError> {
    let given = |key: &str| o.get(key).cloned().unwrap_or(CValue::Null);
    let keys = [PARAM_LOWER, PARAM_NOMINAL, PARAM_UPPER];
    if keys.iter().all(|k| given(k) == CValue::Null) {
        return Ok(CValue::Null);
    }
    if given(PARAM_NOMINAL) == CValue::Null {
        return Err(schema("a deviation needs the nominal from which it is taken"));
    }
    let target: Members = keys.iter().map(|k| ((*k).to_string(), given(k))).collect();
    check_target(&target, row).map_err(|m| schema(&m))?;
    Ok(CValue::Obj(target))
}

// ------------------------------------------------------------------ the command

/// What was measured beside the value. The pattern names each field, so that a new one cannot go
/// missing.
fn diagnostics_value(d: &RelationDiagnostics) -> CValue {
    let RelationDiagnostics { angle, at, radial, axial } = d;
    let numbers = [("angle", angle), ("axial", axial), ("radial", radial)];
    let mut out: BTreeMap<String, CValue> =
        numbers.into_iter().filter_map(|(k, v)| v.map(|v| (k.to_string(), num(v)))).collect();
    if let Some(at) = at {
        out.insert("at".to_string(), nums(at));
    }
    CValue::Obj(out)
}

/// Why there is no value. The kernel says of two features that they are not parallel, or too nearly so;
/// this adds by how much, so that a caller can decide whether to allow it. The angle is the value of the
/// variant that measures it between the same two features.
fn refusal(relate: &Relate, geometry: &[ElementGeom<'_>; 2], allowed: f64, e: &ConstructError) -> BusError {
    let off = || {
        let row = RelationRow::find(&relate.row().variant.replace("_distance", "_angle"))?;
        let params = ConstructParams::new(0.0, 0.0).ok()?;
        let decl = relate.declare(&params);
        let [first, second] = decl.inputs() else { return None };
        let angle = Relate::new(row, first.id(), second.id()).ok()?;
        Some(run(&angle, geometry, &params).ok()?.output().as_value()?.value())
    };
    let m = match e {
        ConstructError::Undefined { reason: UndefinedReason::NotParallel } => off().map(|off| {
            format!("{e}: the features are {off:.3e} rad from parallel, and angular_threshold allows {allowed:e} rad")
        }),
        ConstructError::IllConditioned(_) => off().map(|off| {
            format!("the lines are {off:.3e} rad from parallel, and angular_threshold asks for {allowed:e} rad: so near to parallel, their shortest distance depends on where far away they cross")
        }),
        _ => None,
    };
    m.map_or_else(|| construct_error(e), |m| BusError::Precondition(PreconditionReason::False, Detail::new(&m)))
}

/// Measures two features of the state `view`: the event of the new element (REQ-KRN.CONS.REL.CMD-001
/// to -005).
pub fn run_relate(
    view: &dyn StateView,
    call: &CValue,
    namespace: Uuid,
    source: &mut dyn ObservationSource,
) -> Result<TreeEvent, BusError> {
    let CValue::Obj(o) = call else { return Err(schema("parameters must be an object")) };
    let Some(CValue::Str(variant)) = o.get("variant") else { return Err(schema("variant must be a text")) };
    let row = offered().find(|r| r.variant == variant).ok_or_else(|| schema("variant is not one of the variants"))?;
    let kind = quantity(row.output);
    let target = target_of(o, row)?;
    let toward = toward_of(o)?;
    let angular = match o.get("angular_threshold") {
        None | Some(CValue::Null) => angular_default(row),
        Some(CValue::Num(x)) => *x,
        Some(_) => return Err(schema("angular_threshold must be a number")),
    };
    if row.limit == Limit::Largest && angular > MOST_TILT {
        return Err(schema(&format!("angular_threshold may be at most {MOST_TILT} rad for {variant}")));
    }
    // No relationship has a threshold for a distance.
    let mut params = ConstructParams::new(angular, 0.0).map_err(|e| construct_error(&e))?;
    match (toward, row.sign) {
        (Some(t), Sign::Toward) => {
            params = toward_params(params, t).map_err(|_| schema("toward is not a direction"))?
        }
        (None, Sign::Toward) => {
            return Err(schema(&format!("{variant} needs toward, the direction in which the value is positive")));
        }
        (Some(_), _) => return Err(schema(&format!("{variant} has no side that toward could name"))),
        (None, _) => {}
    }

    let tree_error = |e: TreeError| to_bus_error(&e);
    let pair = || schema("inputs must be a list of two UUIDs");
    let Some(CValue::Arr(ids)) = o.get("inputs") else { return Err(pair()) };
    let [CValue::Str(first), CValue::Str(second)] = ids.as_slice() else { return Err(pair()) };
    let (first, second) = (Uuid::parse(first).map_err(|_| pair())?, Uuid::parse(second).map_err(|_| pair())?);
    if first == second {
        return Err(schema("the two inputs are the same feature"));
    }
    let stage = StageListing::read(&BusView(view), namespace).map_err(tree_error)?.active_stage;
    let inputs = [input(view, &first, &stage)?, input(view, &second, &stage)?];
    for (i, kinds, place) in [(&inputs[0], row.first, "first"), (&inputs[1], row.second, "second")] {
        if !kinds.contains(&i.feature.primitive()) {
            let names: Vec<&str> = kinds.iter().filter(|k| IN_SPACE.contains(k)).map(|k| k.slug()).collect();
            let (one, got) = (if names.len() > 1 { "one of" } else { "a" }, i.feature.primitive().slug());
            return Err(schema(&format!(
                "the {place} feature of {variant} must be {one} {}, not a {got}{}",
                names.join(", "),
                way_out(kinds, i.feature.primitive())
            )));
        }
    }

    let element = |i: usize| crate::kernel_id(&inputs[i].element);
    let relate = Relate::new(row, element(0)?, element(1)?).map_err(|e| construct_error(&e))?;
    let geometry = [0, 1].map(|i: usize| ElementGeom::Feature(inputs[i].feature.clone()));
    let made = run(&relate, &geometry, &params).map_err(|e| refusal(&relate, &geometry, angular, &e))?;
    let bound = Inputs::bind(made.decl(), &geometry).map_err(|e| construct_error(&e))?;
    let (_, diagnostics) = relate.evaluate_with_diagnostics(&bound, &params).map_err(|e| construct_error(&e))?;
    let measured = made.output().as_value().ok_or_else(|| internal("a relationship gave a feature"))?;

    let stands = obj([("angular_threshold", num(angular)), (PARAM_TOWARD, toward.map_or(CValue::Null, |t| nums(&t)))]);
    let params_digest = valued::digest_of(&stands).map_err(tree_error)?;
    let value = obj([
        (kind, num(measured.value())),
        ("algorithm", text(row.algorithm)),
        ("diagnostics", diagnostics_value(&diagnostics)),
        ("inputs", used(made.decl(), &inputs)?),
        ("output_digest", text(made.output_digest().as_str())),
        ("params", stands),
        ("params_digest", text(params_digest.as_str())),
        ("target", target),
    ]);
    let place = Place::of_call(&BusView(view), o, stage, namespace, source).map_err(tree_error)?;
    place.event(RELATE, value).map_err(tree_error)
}

// ------------------------------------------------------------------ what the event means

fn wrong(m: &str) -> TreeError {
    TreeError::Schema(format!("the value of the relationship: {m}"))
}

/// Whether `value` is one that the command can give for the variant of its algorithm: what it measures,
/// or what is wrong. The number is not computed again, because the values of the features are not here.
/// `output_digest` finds a number that was damaged, but not one that was forged with its digest.
pub fn check(value: &CValue) -> Result<QuantityKind, TreeError> {
    let CValue::Obj(o) = value else { return Err(wrong("it is not an object")) };
    let algorithm =
        ConstructAlgorithmId::parse(text_of(o, "algorithm")?).map_err(|_| wrong("algorithm is not an ID"))?;
    let row = RELATIONS.iter().find(|r| r.algorithm == algorithm.to_string());
    let row = row.ok_or_else(|| wrong("the algorithm is not one of a relationship that this version knows"))?;
    let kind = row.output;
    let keys =
        ["algorithm", "diagnostics", "inputs", "output_digest", "params", "params_digest", "target", quantity(kind)];
    if o.len() != keys.len() || !keys.iter().all(|k| o.contains_key(*k)) {
        return Err(wrong(&format!("it must have exactly the keys {}", keys.join(", "))));
    }
    let measured = number(o, quantity(kind))?;
    if (kind == QuantityKind::Angle && !ANGLES.contains(&measured)) || (row.sign == Sign::Unsigned && measured < 0.0) {
        return Err(wrong("the number is out of range"));
    }
    let exact = ConstructedElement::value(measured, kind).map_err(|_| wrong("it has no number"))?;
    if digest(o, "output_digest")? != exact.digest() {
        return Err(wrong("output_digest is not the digest of the number"));
    }

    let Some(CValue::Arr(inputs)) = o.get("inputs") else { return Err(wrong("inputs is not a list")) };
    crate::shape::check_inputs(inputs)?;
    let part = |i: &CValue, key: &str| if let CValue::Obj(i) = i { i.get(key).cloned() } else { None };
    let roles = [text("first"), text("second")].map(Some);
    if !matches!(inputs.as_slice(), [a, b] if [part(a, "role"), part(b, "role")] == roles && part(a, "element") != part(b, "element"))
    {
        return Err(wrong("there must be two features, the first and the second"));
    }

    let Some(CValue::Obj(diagnostics)) = o.get("diagnostics") else {
        return Err(wrong("diagnostics is not an object"));
    };
    let beside = measured_beside(row);
    if diagnostics.len() != beside.len() || !beside.iter().all(|k| diagnostics.contains_key(*k)) {
        return Err(wrong(&format!("the diagnostics of {} are not its own", row.variant)));
    }
    for (key, v) in diagnostics {
        let good = match key.as_str() {
            "angle" => matches!(v, CValue::Num(x) if ANGLES.contains(x)),
            "axial" => matches!(v, CValue::Num(x) if *x >= 0.0),
            "at" => crate::is_vector(v),
            _ => matches!(v, CValue::Num(_)),
        };
        if !good {
            return Err(wrong(&format!("{key} is out of range")));
        }
    }

    let Some(stands @ CValue::Obj(params)) = o.get("params") else { return Err(wrong("params is not an object")) };
    let angular = number(params, "angular_threshold")?;
    let toward = params.get(PARAM_TOWARD);
    if params.len() != 2 || toward.is_none() {
        return Err(wrong("params must have exactly the keys angular_threshold, toward"));
    }
    if ConstructParams::new(angular, 0.0).is_err() || (row.limit == Limit::Largest && angular > MOST_TILT) {
        return Err(wrong("angular_threshold is out of range"));
    }
    let names_a_side = match toward {
        Some(CValue::Null) => false,
        Some(v @ CValue::Arr(a)) if crate::is_vector(v) && a.iter().any(|x| *x != CValue::Num(0.0)) => true,
        _ => return Err(wrong("toward is neither null nor a direction")),
    };
    if names_a_side != (row.sign == Sign::Toward) {
        return Err(wrong(&format!("toward is missing, or {} has no use for it", row.variant)));
    }
    if digest(o, "params_digest")? != valued::digest_of(stands)? {
        return Err(wrong("params_digest is not the digest of params"));
    }
    match o.get("target") {
        Some(CValue::Null) => {}
        Some(CValue::Obj(target)) => check_target(target, row).map_err(|m| wrong(&m))?,
        _ => return Err(wrong("target is neither null nor an object")),
    }
    Ok(kind)
}

/// The diagnostics that a variant measures, by name.
fn measured_beside(row: &RelationRow) -> &'static [&'static str] {
    match (row.relation, row.limit) {
        (Relation::PointCircle, _) => &["axial", "radial"],
        (_, Limit::Largest) => &["angle", "at"],
        (_, Limit::Smallest) => &["angle"],
        (_, Limit::Unused) => &[],
    }
}

/// The digest and the value that an event brings; `schema` when either is not right.
pub fn value_of(body: &CValue) -> Result<(Digest, &CValue), TreeError> {
    let (digest, value) = valued::read(RELATE, body)?;
    check(value)?;
    Ok((digest, value))
}

fn translate(body: &CValue) -> Result<Vec<TreeEvent>, TreeError> {
    let (_, value) = valued::read(RELATE, body)?;
    valued::tree_events(RELATE, body, &format!("relation.{}", quantity(check(value)?)))
}

/// Registers the event and the two element types.
pub(crate) fn register_types(registry: &mut ElementTypeRegistry) -> Result<(), TreeError> {
    for element_type in RELATION_TYPES {
        let schema = obj([("type", text("object")), ("description", text("The value of KRN.CONS.REL.CMD."))]);
        registry.register(ElementTypeDef::new(element_type, schema, "relation")?)?;
    }
    registry.register_event(RELATE, translate)
}

// ------------------------------------------------------------------ bus

/// The handler of the command.
pub struct RelateHandler {
    namespace: Uuid,
    source: SharedSource,
}

impl fmt::Debug for RelateHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelateHandler").finish_non_exhaustive()
    }
}

/// The result of the command: the value without what the caller has just named, which stands in the
/// project.
fn result_of(body: &CValue) -> Result<CValue, BusError> {
    let (digest, value) = value_of(body).map_err(|e| to_bus_error(&e))?;
    let (CValue::Obj(body), CValue::Obj(value)) = (body, value) else { return Err(internal("not an object")) };
    let mut out = value.clone();
    for key in ["params", "params_digest", "target"] {
        out.remove(key);
    }
    out.insert("digest".to_string(), text(digest.as_str()));
    out.insert("element".to_string(), body.get("id").cloned().unwrap_or(CValue::Null));
    crate::shape::warn(&mut out);
    Ok(CValue::Obj(out))
}

impl Handler for RelateHandler {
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
        let made = run_relate(view, params.value(), self.namespace, &mut *source)?;
        let result = result_of(&made.body)?;
        Ok((vec![Event::new(EventType::new(&made.event_type)?, made.body)], Some(result)))
    }
}

/// Registers the command with its handler.
pub(crate) fn register(set: &mut HandlerSet, namespace: Uuid, source: &SharedSource) -> Result<(), BusError> {
    let def = command_def().map_err(|e| internal(&format!("relationship definition: {e}")))?;
    set.register(def, Box::new(RelateHandler { namespace, source: Arc::clone(source) }))
}

// ------------------------------------------------------------------ the definition

/// What goes into each variant, as a caller reads it.
fn pairs() -> String {
    let names = |kinds: &[Primitive]| {
        let there: Vec<&str> = kinds.iter().filter(|k| IN_SPACE.contains(k)).map(|k| k.slug()).collect();
        if there.len() > 1 {
            "centre".to_string()
        } else {
            there.join("")
        }
    };
    offered().map(|r| format!("{}: {} + {}", r.variant, names(r.first), names(r.second))).collect::<Vec<_>>().join("; ")
}

fn params_schema() -> CValue {
    let variants: Vec<&str> = offered().map(|r| r.variant).collect();
    let inputs = format!(
        "The two features, in the order of the variant, each with a current value in the active stage. {}. `centre` is a point or the centre of a circle, a sphere, an ellipse, a slot or a rectangle. A cylinder has no ends here: what is measured may lie far from the part.",
        pairs()
    );
    let quantity = |d: &str| {
        obj([
            ("type", text("string")),
            ("x-untrusted", CValue::Bool(true)),
            (
                "description",
                text(&format!("{d} A decimal number without an exponent and its unit, such as 12.500 mm; at most {MAX_NUMBER} characters before the unit. Kept as you write it.")),
            ),
        ])
    };
    object(
        &["inputs", "name", "variant"],
        vec![
            ("angular_threshold", saying(angular_threshold(), &format!("For the distance of parallel things, the largest angle by which they may differ from parallel, at most {MOST_TILT} rad. For the distance of two lines, the smallest angle between lines that are not exactly parallel. If omitted, {ANGULAR_THRESHOLD:e} rad for parallel things, which fitted features hardly ever keep, so name what you accept; and {SMALLEST_ANGLE:e} rad for two lines. No other variant uses it."))),
            ("id", id("Imported ID of the new element, kept unchanged; omit it to get a new UUIDv7.")),
            (
                "inputs",
                obj([
                    ("type", text("array")),
                    ("items", feature_input()),
                    ("minItems", CValue::Num(2.0)),
                    ("maxItems", CValue::Num(2.0)),
                    ("description", text(&inputs)),
                ]),
            ),
            (PARAM_LOWER, quantity("The lower limit of the deviation from the nominal, less than the upper one; with a minus sign below the nominal.")),
            ("name", name_schema()),
            (PARAM_NOMINAL, quantity("The nominal value, for a report. It changes nothing in the result, and nothing is decided with it.")),
            ("parent", id("Parent group UUID; the root group if omitted.")),
            (PARAM_TOWARD, three(ratio(), "The direction in which the value is positive: it is the greater the further the first feature lies that way. Needed for point_plane and deviation_along, refused for anything else. Any length; for a plane at least 0.1 rad away from the plane itself.")),
            (PARAM_UPPER, quantity("The upper limit of the deviation from the nominal.")),
            ("variant", choices(&variants, "What is measured. Two lines have the length of their common perpendicular. line_plane_distance and plane_plane_distance are for parallel things only.")),
        ],
    )
}

fn result_schema() -> CValue {
    let diagnostics = object(
        &[],
        vec![
            ("angle", saying(angle(), "For a distance between two lines the angle between them. For parallel things the angle by which they differ from parallel.")),
            ("at", three(length(), "Where the distance of two parallel things was taken: the stored point of the first. Elsewhere it differs by up to the way from there times the sine of `angle`.")),
            ("axial", saying(length(), "The distance from the plane of the circle, never negative.")),
            ("radial", saying(length(), "The distance from the circle within its plane, positive outside.")),
        ],
    );
    let input = object(
        &["digest", "element", "role"],
        vec![
            ("digest", digest_schema("The digest of the value that was used.")),
            ("element", id("The feature.")),
            crate::defs::input_optimum(),
            ("role", described("string", "`first` or `second`.")),
        ],
    );
    object(
        &["algorithm", "diagnostics", "digest", "element", "inputs", "output_digest"],
        vec![
            ("algorithm", described("string", "The algorithm ID.")),
            ("angle", saying(angle(), "The angle, from 0 to a quarter turn; only for the variants that end with `_angle`.")),
            ("diagnostics", saying(diagnostics, "What was measured beside it. Only what this variant measures is there.")),
            ("digest", digest_schema("The digest of the stored value, parameters and nominal included.")),
            ("element", id("The new element's ID.")),
            (
                "inputs",
                obj([("type", text("array")), ("items", input), ("description", text("The two features, as they were used."))]),
            ),
            ("length", saying(length(), "The distance, for the variants that give one. From a sphere and from the wall of a cylinder it is positive outside and negative inside; for point_plane and deviation_along it is positive toward `toward`; anything else is never negative.")),
            ("output_digest", digest_schema("The digest of the exact value.")),
            fid_fit_cmd::proof::warnings_schema(),
        ],
    )
}

/// The definition of `construct.relate_elements@1`.
pub fn command_def() -> Result<CommandDef, DefError> {
    let algorithms: Vec<&str> = RELATIONS.iter().map(|r| r.algorithm).collect();
    CommandDef::from_value(obj([
        ("id", text(COMMAND)),
        ("major", CValue::Num(1.0)),
        ("title", text("Measure between two features")),
        (
            "description",
            text("Measures the distance or the angle between two features and keeps it in the project as an element, with a nominal and its limits if you name them. It does not decide whether the value lies within the limits."),
        ),
        ("params_schema", params_schema()),
        ("result_schema", result_schema()),
        ("side_effect", text("W2")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("none")),
        ("fs_effect", text("none")),
        ("undo", text("head_move")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", strs(&[RELATE])),
        ("algorithms", strs(&algorithms)),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_number_and_its_unit_are_taken_apart() {
        for (given, number, unit) in
            [("12.500 mm", "12.500", "mm"), ("+0.05mm", "+0.05", "mm"), ("-3 um", "-3", "um"), ("1 in", "1", "in")]
        {
            let a = authored("x", given, QuantityKind::Length).unwrap();
            assert_eq!((a.number, a.unit.symbol()), (number, unit), "{given}");
        }
        for bad in ["", "5", "1  mm", "1,5 mm", "\u{b5}m", "5 \u{b5}m", "5 MM", "5 deg"] {
            let m = authored("x", bad, QuantityKind::Length).err().unwrap();
            assert!(m.contains("without an exponent and a unit of length, one of m, "), "{bad}: {m}");
        }
        assert_eq!(offered().count(), RELATIONS.len());
    }
}
