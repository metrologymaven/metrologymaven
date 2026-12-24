//! `construct.infer_feature_type@1` (R1, D0): which feature a point set shows. Spec node
//! `KRN.CONS.AUTO.INFER`; the rules are those of [`fid_construct::infer`].
//!
//! It makes no element and journals nothing. The normals of the points, which a point set of the project
//! does not have, come with the call.

use std::collections::BTreeMap;
use std::f64::consts::FRAC_PI_2;
use std::fmt;

use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::CValue;
use fid_construct::infer::{
    command_row, infer, Entry, InferParams, Outcome, Ranking, ALGORITHM, CANDIDATES, MAX_POINTS,
};
use fid_fit::contract::{PointsView, Primitive};
use fid_fit_cmd::defs::{described, digest, id, length, object, ratio, saying, strs, three};
use fid_fit_cmd::shape::feature_value;
use fid_fit_cmd::{fit_error, num, obj, text};
use fid_geo_cmd::given::{points_of, POINT_SET_TYPE};
use fid_geo_cmd::valued;
use fid_project::{StageListing, Uuid};
use fid_project_cmd::tree::to_bus_error;
use fid_project_cmd::BusView;
use fid_registry::{CommandDef, DefError};

use crate::defs::{angle, choices, feature_schema};
use crate::{construct_error, internal, schema};

const LIFECYCLE_SINCE: &str = "2026-12-22";

type Object = BTreeMap<String, CValue>;

fn given<'o>(o: &'o Object, key: &str) -> Option<&'o CValue> {
    o.get(key).filter(|v| !matches!(v, CValue::Null))
}

fn number(o: &Object, key: &str) -> Result<f64, BusError> {
    match given(o, key) {
        Some(CValue::Num(x)) => Ok(*x),
        Some(_) => Err(schema(&format!("{key} must be a number"))),
        None => Err(schema(&format!("{key} must be there"))),
    }
}

/// The normals of the call, one for each of `n` points, made to unit length.
fn normals_of(v: &CValue, n: usize) -> Result<Vec<f64>, BusError> {
    let bad = || schema(&format!("normals must be {n} directions of three numbers, one for each point"));
    let CValue::Arr(list) = v else { return Err(bad()) };
    if list.len() != n {
        return Err(bad());
    }
    let mut out = Vec::with_capacity(3 * n);
    for (i, d) in list.iter().enumerate() {
        let CValue::Arr(d) = d else { return Err(bad()) };
        let [CValue::Num(x), CValue::Num(y), CValue::Num(z)] = d.as_slice() else { return Err(bad()) };
        let unit = fid_fit::contract::unit_direction([*x, *y, *z]);
        out.extend(unit.map_err(|_| schema(&format!("normal {i} has no direction")))?);
    }
    Ok(out)
}

/// The least points for each candidate: what its fit needs, or what the call says.
fn min_points_of(o: &Object) -> Result<[u32; 6], BusError> {
    let mut out = CANDIDATES.map(|(p, _)| u32::try_from(p.requirement().min_points).unwrap_or(u32::MAX));
    let Some(v) = given(o, "min_points") else { return Ok(out) };
    let CValue::Obj(all) = v else { return Err(schema("min_points must be an object")) };
    for (key, v) in all {
        let place = CANDIDATES.iter().position(|(p, _)| p.slug() == key);
        let slot = place.and_then(|i| out.get_mut(i));
        let slot = slot.ok_or_else(|| schema("min_points names something that is not a candidate"))?;
        let most = MAX_POINTS as f64;
        match v {
            CValue::Num(x) if *x >= f64::from(*slot) && *x <= most && x.fract() == 0.0 => *slot = *x as u32,
            _ => {
                return Err(schema(&format!(
                    "min_points of {key} must be a whole number from {slot}, which its fit needs"
                )))
            }
        }
    }
    Ok(out)
}

fn entry(e: &Entry) -> CValue {
    let mut out = BTreeMap::from([
        ("eligible".to_string(), CValue::Bool(e.ineligible.is_none())),
        ("kind".to_string(), text(e.primitive.slug())),
        ("parameters".to_string(), CValue::Num(f64::from(e.parameters))),
    ]);
    if let Some(why) = e.ineligible {
        out.insert("reason".to_string(), text(why.as_str()));
    }
    match &e.outcome {
        Outcome::Failed(error) => {
            out.insert("error".to_string(), text(error.code()));
            out.insert("message".to_string(), text(&error.to_string()));
        }
        Outcome::Fitted { feature, rms, max_abs, normal_angle } => {
            out.insert("rms".to_string(), num(*rms));
            out.insert("max_abs".to_string(), num(*max_abs));
            if let Some(a) = normal_angle {
                out.insert("normal_angle".to_string(), num(*a));
            }
            if let Some(f) = feature_value(feature) {
                out.insert("feature".to_string(), f);
            }
        }
    }
    CValue::Obj(out)
}

fn result(r: &Ranking, points: usize, input: &str, params: &str) -> CValue {
    obj([
        ("algorithm", text(ALGORITHM)),
        ("ambiguous", CValue::Bool(r.ambiguous)),
        ("input_digest", text(input)),
        ("output_digest", text(r.digest().as_str())),
        ("params_digest", text(params)),
        ("points", CValue::Num(points as f64)),
        ("ranking", CValue::Arr(r.entries.iter().map(entry).collect())),
        ("selected", r.selected.map_or(CValue::Null, |p| text(p.slug()))),
    ])
}

/// Runs the command on the state `view`.
pub fn run_infer(view: &dyn StateView, call: &CValue, namespace: Uuid) -> Result<CValue, BusError> {
    let CValue::Obj(o) = call else { return Err(schema("parameters must be an object")) };
    let element = if let Some(CValue::Str(s)) = o.get("element") { Uuid::parse(s).ok() } else { None };
    let element = element.ok_or_else(|| schema("element must be a UUID"))?;
    let form = number(o, "form_limit")?;
    // Without normals the gate decides nothing, so a call that has only one of the two is a mistake.
    let gate = match (given(o, "normals"), given(o, "normal_angle_gate")) {
        (Some(_), Some(_)) => number(o, "normal_angle_gate")?,
        (None, None) => FRAC_PI_2,
        (Some(_), None) => return Err(schema("normals need a normal_angle_gate")),
        (None, Some(_)) => return Err(schema("normal_angle_gate is only for a call with normals")),
    };
    let least = min_points_of(o)?;
    let params = InferParams::new(form, gate, least).map_err(|e| construct_error(&e))?;
    let stage = StageListing::read(&BusView(view), namespace).map_err(|e| to_bus_error(&e))?.active_stage;
    let (input, value) = valued::current_value(view, &element, POINT_SET_TYPE, &stage)?;
    let points = points_of(value).map_err(|e| internal(&e.to_string()))?;
    if points.is_empty() || points.len() > MAX_POINTS {
        let m =
            format!("the point set has {} points, and this is for 1 to {MAX_POINTS} hits on one feature", points.len());
        return Err(BusError::Validation(ValidationReason::InputLimit, Detail::new(&m)));
    }
    let normals = given(o, "normals").map(|v| normals_of(v, points.len())).transpose()?;
    let xyz: Vec<f64> = points.iter().flatten().copied().collect();
    let pts = PointsView::new(&xyz, normals.as_deref()).map_err(|e| fit_error(&e))?;
    let ranking = infer(&pts, &params).map_err(|e| construct_error(&e))?;
    // What the result depends on beside the points: the limits and the normals, as they were used.
    let used = obj([
        ("form_limit", num(form)),
        ("min_points", CValue::Arr(least.iter().map(|n| CValue::Num(f64::from(*n))).collect())),
        ("normal_angle_gate", if normals.is_some() { num(gate) } else { CValue::Null }),
        ("normals", normals.as_deref().map_or(CValue::Null, fid_fit_cmd::nums)),
    ]);
    let used = valued::digest_of(&used).map_err(|e| to_bus_error(&e))?;
    Ok(result(&ranking, points.len(), input.as_str(), used.as_str()))
}

struct InferHandler {
    namespace: Uuid,
}

impl fmt::Debug for InferHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InferHandler").finish_non_exhaustive()
    }
}

impl Handler for InferHandler {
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
        Ok((Vec::new(), Some(run_infer(view, params.value(), self.namespace)?)))
    }
}

/// Registers the command with its handler.
pub(crate) fn register(set: &mut HandlerSet, namespace: Uuid) -> Result<(), BusError> {
    let def = command_def().map_err(|e| internal(&format!("inference definition: {e}")))?;
    set.register(def, Box::new(InferHandler { namespace }))
}

// ------------------------------------------------------------------ the definition

fn array(items: CValue, d: &str) -> CValue {
    obj([("type", text("array")), ("items", items), ("description", text(d))])
}

fn params_schema() -> CValue {
    let least = CANDIDATES
        .iter()
        .map(|(p, _)| {
            (p.slug(), described("integer", &format!("At least {}, which the fit needs.", p.requirement().min_points)))
        })
        .collect();
    object(
        &["element", "form_limit"],
        vec![
            ("element", id(&format!("The point set, 1 to {MAX_POINTS} hits on one feature, with a current value in the active stage."))),
            ("form_limit", saying(length(), "The largest distance of a point from a feature that still counts as that feature, greater than 0. It has to allow for the form of the part and the noise of the probe.")),
            ("min_points", saying(object(&[], least), "The fewest points at which each feature is tried. If omitted, what its fit needs; with so few, any points fit exactly, so name more where you can.")),
            ("normal_angle_gate", saying(angle(), "The largest angle between a normal and the feature, greater than 0 and at most a quarter turn. Needed with normals, and only then.")),
            ("normals", array(three(ratio(), "The direction from which the point was probed, or the normal of the surface there; any length."), "One for each point, in the order of the point set. All of them have to point to the same side of the feature.")),
        ],
    )
}

fn result_schema() -> CValue {
    let kinds = CANDIDATES.map(|(p, _)| p);
    let slugs = kinds.map(Primitive::slug);
    let entry = object(
        &["eligible", "kind", "parameters"],
        vec![
            ("eligible", described("boolean", "Whether the points can be this feature.")),
            ("error", described("string", "The code of the failed fit.")),
            ("feature", feature_schema(&kinds)),
            ("kind", choices(&slugs, "The feature.")),
            ("max_abs", saying(length(), "The largest distance of a point from it.")),
            ("message", described("string", "What the failed fit says.")),
            ("normal_angle", saying(angle(), "The largest angle between a normal and the feature.")),
            ("parameters", described("integer", "The number of its parameters.")),
            ("reason", choices(&["form", "no_fit", "normals"], "Why it is not eligible: a point is too far from it, it was not fitted, or the normals do not agree.")),
            ("rms", saying(length(), "The root mean square of the distances.")),
        ],
    );
    let selected = obj([
        ("type", CValue::Arr(vec![text("string"), text("null")])),
        ("description", text("The first eligible feature, or null if there is none. Do not take it for certain if ambiguous is true.")),
    ]);
    let members = vec![
        ("algorithm", described("string", "The algorithm ID.")),
        ("ambiguous", described("boolean", "Whether more than one feature is eligible. Then the points do not tell them apart, and the one with the fewest parameters is selected.")),
        ("input_digest", digest("The digest of the point set.")),
        ("output_digest", digest("The digest of the exact ranking.")),
        ("params_digest", digest("The digest of the limits and the normals that were used.")),
        ("points", described("integer", "The number of points.")),
        ("ranking", array(entry, "All six features: the eligible ones by the number of their parameters and then by rms, then the others.")),
        ("selected", selected),
    ];
    let required: Vec<&str> = members.iter().map(|(k, _)| *k).collect();
    object(&required, members)
}

/// The definition of `construct.infer_feature_type@1`.
pub fn command_def() -> Result<CommandDef, DefError> {
    let row = command_row().map_err(|e| DefError::BadAlgorithm(e.to_string()))?;
    CommandDef::from_value(obj([
        ("id", text(row.command().name())),
        ("major", CValue::Num(f64::from(row.command().major()))),
        ("title", text("Which feature was probed")),
        ("description", text("Tries a point, a line, a plane, a circle, a sphere and a cylinder on a few points, and ranks those that fit within the limits. It makes nothing in the project, and it says when the points do not tell two features apart.")),
        ("params_schema", params_schema()),
        ("result_schema", result_schema()),
        ("side_effect", text(row.side_effect().as_str())),
        ("mcp_projection", text("exposed")),
        ("determinism", text(row.determinism().as_str())),
        ("idempotency", text("natural")),
        ("fs_effect", text("none")),
        ("undo", text("not_undoable")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", CValue::Arr(Vec::new())),
        ("algorithms", strs(&[ALGORITHM])),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))?
    .with_example(r#"{"element":"ELEMENT_ID","form_limit":{"unit":"mm","value":"0.05"}}"#)
}
