//! A fit through the centres of features as a command, `construct.fit_centres@1`: a bolt circle through
//! its holes, a plane through balls. Spec node `KRN.CONS.ELEM.FITC` (CONSTITUTION C1, C3, §8 no panics).
//!
//! The computation is `fid_construct::elem_fitc`. The value has the members of a constructed feature
//! that `fid_construct_cmd::shape` describes, without `reversed` and `swapped`, and what a fit says
//! beside its feature:
//!
//! | member | what |
//! |---|---|
//! | `algorithm` | `construct.fit_centres.ls@1.0.0` |
//! | `fit` | the algorithm ID of the fit inside, `fit.circle3.ls@1.0.0` |
//! | `inputs` | the features in the order of the call, with the digests of their values |
//! | `params`, `params_digest` | `primitive`, and in `fit` every parameter of the fit inside |
//! | `feature`, `output_digest` | the fitted feature, and the digest of its exact numbers |
//! | `redundancy` | how many centres there are beyond those that the fit needs |
//! | `diagnostics`, `residuals`, `stats` | as for a fit to points, one residual for each input in their order |

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::handler::{Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::CValue;
use fid_construct::contract::{ConstructParams, Construction, ElementGeom, Inputs, QuantityKind, MAX_INPUTS};
use fid_construct::elem_fitc::{
    command_row, has_centre, inner, FitCentres, FitCentresError, ALG_FIT_CENTRES, CMD_FIT_CENTRES, PARAM_PRIMITIVE,
    ROLE, TARGETS,
};
use fid_fit::contract::Primitive;
use fid_fit_cmd::defs::{cond, described, diagnostics_schema, digest as digest_schema, id, object, residual};
use fid_fit_cmd::defs::{saying, stats_schema, strs};
use fid_fit_cmd::shape::{check_fit, digest, exactly, feature_value, text as text_of};
use fid_fit_cmd::{element_type, fit_error, fit_members, obj, params_value, text};
use fid_geo_cmd::valued::{self, Place};
use fid_project::{ElementTypeRegistry, ObservationSource, StageListing, TreeError, TreeEvent, Uuid};
use fid_project_cmd::tree::to_bus_error;
use fid_project_cmd::{BusView, SharedSource};
use fid_registry::{CommandDef, DefError};
use fid_types::Digest;

use crate::defs::{choices, feature_input, feature_schema, name_schema, LIFECYCLE_SINCE};
use crate::{construct_error, input, internal, kernel_id, schema, used, Input, IN_SPACE};

/// The type of the event, which is the ID of the command.
pub const FIT_CENTRES: &str = CMD_FIT_CENTRES;

// ------------------------------------------------------------------ the command

fn fit_centres_error(e: &FitCentresError) -> BusError {
    e.fit.as_ref().map_or_else(|| construct_error(&e.error), |fit| fit_error(fit))
}

/// The features of the call: at least two, each once, and each with a centre.
fn features(view: &dyn StateView, o: &BTreeMap<String, CValue>, stage: &Uuid) -> Result<Vec<Input>, BusError> {
    let bad = || schema("inputs must be a list of UUIDs");
    let Some(CValue::Arr(ids)) = o.get("inputs") else { return Err(bad()) };
    if ids.len() > MAX_INPUTS {
        return Err(schema(&format!("there are more than {MAX_INPUTS} inputs")));
    }
    let id = |v: &CValue| if let CValue::Str(s) = v { Uuid::parse(s).ok() } else { None };
    let ids = ids.iter().map(id).collect::<Option<Vec<Uuid>>>().ok_or_else(bad)?;
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for element in &ids {
        if !seen.insert(element.to_string()) {
            return Err(schema(&format!("{element} is there twice, and would count twice in the fit")));
        }
        let one = input(view, element, stage)?;
        let kind = one.feature.primitive();
        if !has_centre(kind) {
            let m = format!("{element} is a {}, which has no centre", kind.slug());
            return Err(BusError::Validation(ValidationReason::Schema, Detail::new(&m)));
        }
        out.push(one);
    }
    Ok(out)
}

/// How many of `n` centres there are beyond those that the fit of `target` needs. With none, the fit goes
/// through every centre, and its residuals say nothing.
fn redundancy(target: Primitive, n: usize) -> usize {
    n.saturating_sub(target.requirement().min_points)
}

/// Fits a feature through the centres of others on the state `view`: the event of the new element
/// (REQ-KRN.CONS.ELEM.FITC-001 to -005).
pub fn run_fit_centres(
    view: &dyn StateView,
    call: &CValue,
    namespace: Uuid,
    source: &mut dyn ObservationSource,
) -> Result<TreeEvent, BusError> {
    let CValue::Obj(o) = call else { return Err(schema("parameters must be an object")) };
    let named = match o.get(PARAM_PRIMITIVE) {
        Some(CValue::Str(s)) => TARGETS.iter().find(|(p, _)| p.slug() == s),
        _ => None,
    };
    let of_target = named.and_then(|(p, number)| inner(*p).map(|(_, params)| (*p, *number, params)));
    let (target, number, fit_params) =
        of_target.ok_or_else(|| schema(&format!("{PARAM_PRIMITIVE} is not one of its values")))?;
    let tree_error = |e: TreeError| to_bus_error(&e);

    let stage = StageListing::read(&BusView(view), namespace).map_err(tree_error)?.active_stage;
    let inputs = features(view, o, &stage)?;
    let ids = inputs.iter().map(|i| kernel_id(&i.element)).collect::<Result<Vec<_>, _>>()?;
    let geometry: Vec<ElementGeom<'_>> = inputs.iter().map(|i| ElementGeom::Feature(i.feature.clone())).collect();

    // The algorithm reads no threshold.
    let params = ConstructParams::new(0.0, 0.0)
        .and_then(|p| p.with(PARAM_PRIMITIVE, QuantityKind::Count, number))
        .map_err(|e| construct_error(&e))?;
    let construction = FitCentres::new(&ids).map_err(|e| construct_error(&e))?;
    let decl = construction.declare(&params);
    let bound = Inputs::bind(&decl, &geometry).map_err(|e| construct_error(&e))?;
    let (element, fit) = construction.evaluate_with_fit(&bound, &params).map_err(|e| fit_centres_error(&e))?;
    let feature = element.as_feature().and_then(feature_value);

    let stands = obj([("fit", params_value(&fit_params)), (PARAM_PRIMITIVE, text(target.slug()))]);
    let params_digest = valued::digest_of(&stands).map_err(tree_error)?;
    let mut value = obj([
        ("algorithm", text(&decl.algorithm().to_string())),
        ("feature", feature.ok_or_else(|| internal("a fit gave a feature that no command here makes"))?),
        ("fit", text(&fit.algorithm.to_string())),
        ("inputs", used(&decl, &inputs)?),
        ("output_digest", text(element.digest().as_str())),
        ("params", stands),
        ("params_digest", text(params_digest.as_str())),
        ("redundancy", CValue::Num(redundancy(target, inputs.len()) as f64)),
    ]);
    if let CValue::Obj(members) = &mut value {
        members.extend(fit_members(&fit).map(|(k, v)| (k.to_string(), v)));
    }
    let place = Place::of_call(&BusView(view), o, stage, namespace, source).map_err(tree_error)?;
    place.event(FIT_CENTRES, value).map_err(tree_error)
}

// ------------------------------------------------------------------ what the event means

fn wrong(m: &str) -> TreeError {
    TreeError::Schema(format!("the value of the fit through centres: {m}"))
}

/// Whether `value` is one that the command can make: the kind of its feature, or what is wrong. The
/// algorithm, the parameters, the number of inputs and the statistics follow from the target and the
/// residuals. The fit is not repeated, because the values of the inputs are not at hand: whether the
/// residuals and the feature belong to them only a replay can tell.
pub fn check(value: &CValue) -> Result<Primitive, TreeError> {
    let keys = [
        "algorithm",
        "diagnostics",
        "feature",
        "fit",
        "inputs",
        "output_digest",
        "params",
        "params_digest",
        "redundancy",
        "residuals",
        "stats",
    ];
    let o = exactly(Some(value), "it", &keys)?;
    if text_of(o, "algorithm")? != ALG_FIT_CENTRES {
        return Err(wrong("the algorithm is not that of this command"));
    }
    let feature = crate::shape::exact_feature(o, &TARGETS.map(|t| t.0))?;
    let (fit, fit_params) = inner(feature).ok_or_else(|| wrong("there is no fit of this feature"))?;
    if text_of(o, "fit")? != fit.algorithm_id().to_string() {
        return Err(wrong("the fit is not the one for this feature"));
    }
    let stands = o.get("params");
    let params = exactly(stands, "params", &["fit", PARAM_PRIMITIVE])?;
    if text_of(params, PARAM_PRIMITIVE)? != feature.slug() || params.get("fit") != Some(&params_value(&fit_params)) {
        return Err(wrong("the parameters are not those of this fit"));
    }
    if digest(o, "params_digest")? != valued::digest_of(stands.unwrap_or(&CValue::Null))? {
        return Err(wrong("params_digest is not the digest of params"));
    }
    let Some(CValue::Arr(inputs)) = o.get("inputs") else { return Err(wrong("inputs is not a list")) };
    crate::shape::check_inputs(inputs)?;
    let least = feature.requirement().min_points;
    if !(least..=MAX_INPUTS).contains(&inputs.len()) {
        return Err(wrong(&format!("a {} does not go through {} centres", feature.slug(), inputs.len())));
    }
    let mut seen = BTreeSet::new();
    for i in inputs {
        let i = crate::shape::one_input(i)?;
        if text_of(i, "role")? != ROLE {
            return Err(wrong("an input is not a centre"));
        }
        if !seen.insert(text_of(i, "element")?) {
            return Err(wrong("an input is there twice"));
        }
    }
    if o.get("redundancy") != Some(&CValue::Num(redundancy(feature, inputs.len()) as f64)) {
        return Err(wrong("redundancy is not the number of centres beyond those that the fit needs"));
    }
    if check_fit(feature, o)? != inputs.len() {
        return Err(wrong("there is not one residual for each input"));
    }
    Ok(feature)
}

/// The digest and the value that an event brings; `schema` when either is not right.
pub fn value_of(body: &CValue) -> Result<(Digest, &CValue), TreeError> {
    let (digest, value) = valued::read(FIT_CENTRES, body)?;
    check(value)?;
    Ok((digest, value))
}

fn translate(body: &CValue) -> Result<Vec<TreeEvent>, TreeError> {
    let (_, value) = valued::read(FIT_CENTRES, body)?;
    valued::tree_events(FIT_CENTRES, body, &element_type(check(value)?))
}

pub(crate) fn register_types(registry: &mut ElementTypeRegistry) -> Result<(), TreeError> {
    registry.register_event(FIT_CENTRES, translate)
}

// ------------------------------------------------------------------ bus

/// The handler of the command.
pub struct FitCentresHandler {
    namespace: Uuid,
    source: SharedSource,
}

impl fmt::Debug for FitCentresHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FitCentresHandler").finish_non_exhaustive()
    }
}

/// The result of the command: the value without the parameters, which stand in the project.
fn result_of(body: &CValue) -> Result<CValue, BusError> {
    let (digest, value) = value_of(body).map_err(|e| to_bus_error(&e))?;
    let (CValue::Obj(body), CValue::Obj(value)) = (body, value) else { return Err(internal("not an object")) };
    let mut out = value.clone();
    out.remove("params");
    out.remove("params_digest");
    out.insert("digest".to_string(), text(digest.as_str()));
    out.insert("element".to_string(), body.get("id").cloned().unwrap_or(CValue::Null));
    crate::shape::warn(&mut out);
    Ok(CValue::Obj(out))
}

impl Handler for FitCentresHandler {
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
        let made = run_fit_centres(view, params.value(), self.namespace, &mut *source)?;
        let result = result_of(&made.body)?;
        Ok((vec![Event::new(EventType::new(&made.event_type)?, made.body)], Some(result)))
    }
}

/// Registers the command with its handler.
pub(crate) fn register(set: &mut HandlerSet, namespace: Uuid, source: &SharedSource) -> Result<(), BusError> {
    let def = command_def().map_err(|e| internal(&format!("definition of the fit through centres: {e}")))?;
    set.register(def, Box::new(FitCentresHandler { namespace, source: Arc::clone(source) }))
}

// ------------------------------------------------------------------ the definition

fn params_schema() -> CValue {
    let there: Vec<&str> = IN_SPACE.iter().filter(|p| has_centre(**p)).map(|p| p.slug()).collect();
    let inputs = format!(
        "The features through whose centres the fit goes, each once and with a current value in the active stage: any of {}. Of each only the centre counts, or the apex of a cone, at the place in space where it is: its height counts as well. Holes that were measured at different depths have to be projected onto one plane first, or the fit of a circle tilts and its residuals show the depths. The order changes a result in its last digits at most.",
        there.join(", ")
    );
    let targets: Vec<String> =
        TARGETS.iter().map(|(p, _)| format!("{} ({} or more)", p.slug(), p.requirement().min_points)).collect();
    let primitive = format!("What is fitted, and how many centres it needs: {}.", targets.join(", "));
    let least = TARGETS.iter().map(|(p, _)| p.requirement().min_points).min().unwrap_or(2);
    object(
        &["inputs", "name", PARAM_PRIMITIVE],
        vec![
            ("id", id("Imported ID of the new feature, kept unchanged; omit it to get a new UUIDv7.")),
            (
                "inputs",
                obj([
                    ("type", text("array")),
                    ("items", feature_input()),
                    ("minItems", CValue::Num(least as f64)),
                    ("maxItems", CValue::Num(MAX_INPUTS as f64)),
                    ("description", text(&inputs)),
                ]),
            ),
            ("name", name_schema()),
            ("parent", id("Parent group UUID; the root group if omitted.")),
            (PARAM_PRIMITIVE, choices(&TARGETS.map(|t| t.0.slug()), &primitive)),
        ],
    )
}

fn result_schema() -> CValue {
    let each = |f: fn(Primitive) -> &'static str| {
        TARGETS.iter().map(|(p, _)| format!("For a {}: {}", p.slug(), f(*p))).collect::<Vec<_>>().join(". ")
    };
    let input = object(
        &["digest", "element", "role"],
        vec![
            ("digest", digest_schema("The digest of the value that was used.")),
            ("element", id("The feature.")),
            crate::defs::input_optimum(),
            ("role", described("string", "What it was to the algorithm: a centre.")),
        ],
    );
    let residuals = obj([
        ("type", text("array")),
        ("items", fid_fit_cmd::defs::length()),
        ("description", text("One for each input, in their order. `stats` says what it is. They are all 0, up to rounding, if `redundancy` is 0.")),
    ]);
    let spread = format!(
        "{}. With few centres rms and std_dev are smaller than the scatter of the centres, because the fit follows them",
        each(residual)
    );
    let mut members = vec![
        ("algorithm", described("string", "The algorithm ID.")),
        ("diagnostics", diagnostics_schema(&each(cond))),
        ("digest", digest_schema("The digest of the stored value, parameters included.")),
        ("element", id("The new feature's ID.")),
        ("feature", feature_schema(&TARGETS.map(|t| t.0))),
        ("fit", described("string", "The algorithm ID of the fit inside.")),
        (
            "inputs",
            obj([
                ("type", text("array")),
                ("items", input),
                ("description", text("The features in the order of the call.")),
            ]),
        ),
        ("output_digest", digest_schema("The digest of the exact feature of the kernel.")),
        ("redundancy", described("integer", "How many centres there are beyond those that the fit needs. With 0 the feature goes through every centre, so the residuals say nothing about how well the centres fit it.")),
        ("residuals", residuals),
        ("stats", saying(stats_schema("described with `stats`"), &spread)),
    ];
    let required: Vec<&str> = members.iter().map(|(k, _)| *k).collect();
    members.push(fid_fit_cmd::proof::warnings_schema());
    object(&required, members)
}

/// The definition of the command.
pub fn command_def() -> Result<CommandDef, DefError> {
    let row = command_row().map_err(|e| DefError::BadAlgorithm(format!("{e:?}")))?;
    let algorithms: Vec<String> = row.algorithms().iter().map(ToString::to_string).collect();
    let algorithms: Vec<&str> = algorithms.iter().map(String::as_str).collect();
    CommandDef::from_value(obj([
        ("id", text(row.command().name())),
        ("major", CValue::Num(f64::from(row.command().major()))),
        ("title", text("Fit through centres")),
        (
            "description",
            text("Fits a circle, a line, a plane or a sphere through the centres of features by least squares of the distances: a bolt circle through its holes, a plane through three balls."),
        ),
        ("params_schema", params_schema()),
        ("result_schema", result_schema()),
        ("side_effect", text(row.side_effect().as_str())),
        ("mcp_projection", text("exposed")),
        ("determinism", text(row.determinism().as_str())),
        ("idempotency", text("none")),
        ("fs_effect", text("none")),
        ("undo", text("head_move")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", strs(&[FIT_CENTRES])),
        ("algorithms", strs(&algorithms)),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}
