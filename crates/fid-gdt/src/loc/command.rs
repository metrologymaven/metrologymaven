//! Parameters and registry [`CommandDef`]s of the checks in a datum reference frame.
//!
//! `{"run", "char", "points"}` and, where they apply, `"true_position": {"mm": [x, y, z]}`,
//! `"direction": [x, y, z]`, `"basic_angle": {"deg": a}`, `"side"`, `"variant"`, `"ends": {"mm": [from, to]}` for an axis, and `"dry_run"`.

use super::{
    bad, eval_for, text, Check, EvalError, EvalInputs, Evaluated, LocRequest, ORIENT_ALG, POSITION_ALG, RESULT_SCHEMA,
    UNIT,
};
use crate::chars::record::ResultStore;
use crate::decide::measured_schema;
use crate::dim::linear::obj;
use crate::dmt_flow::status::Purpose;
use fid_canon::{CValue, CanonError};
use fid_gps::loc::payload::{LocPayload, V3};
use fid_gps::zone::matl::FeatureKind;
use fid_io_reg::Principal;
use fid_registry::def::{CommandDef, DefError};
use std::collections::BTreeMap;

const MAX_PARAMS_BYTES: usize = 64 * 1024;
const MAX_PARAMS_DEPTH: usize = 4;
const ID_PATTERN: &str = "^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$";

fn three(v: &CValue) -> Option<V3> {
    let CValue::Arr(a) = v else { return None };
    match a.as_slice() {
        [CValue::Num(x), CValue::Num(y), CValue::Num(z)] => Some([*x, *y, *z]),
        _ => None,
    }
}

/// The one member of an object, which has to be `unit`.
fn under<'a>(v: &'a CValue, unit: &str) -> Option<&'a CValue> {
    match v {
        CValue::Obj(o) if o.len() == 1 => o.get(unit),
        _ => None,
    }
}

/// The parameters in `o`, but for `dry_run`.
pub(super) fn read_request<'a>(check: Check, o: &'a BTreeMap<String, CValue>) -> Result<LocRequest<'a>, EvalError> {
    let own: &[&str] = match check {
        Check::Position => &["true_position"],
        Check::Angularity => &["basic_angle"],
        Check::Parallelism | Check::Perpendicularity => &[],
    };
    let shared = ["char", "direction", "dry_run", "ends", "points", "run", "side", "variant"];
    if !o.keys().all(|k| shared.contains(&k.as_str()) || own.contains(&k.as_str())) {
        return Err(bad("unknown parameter"));
    }
    let string = |k: &str| match o.get(k) {
        None => Ok(None),
        Some(CValue::Str(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(bad("parameter is not a string")),
    };
    let required = |k: &str| string(k)?.ok_or(bad("missing required parameter"));
    let at = |v: &CValue| under(v, "mm").and_then(three).ok_or(bad("true_position is not three numbers under mm"));
    let between = |v: &CValue| match under(v, "mm") {
        Some(CValue::Arr(a)) => match a.as_slice() {
            [CValue::Num(from), CValue::Num(to)] => Ok([*from, *to]),
            _ => Err(bad("ends is not two numbers under mm")),
        },
        _ => Err(bad("ends is not two numbers under mm")),
    };
    let degrees = |v: &CValue| match under(v, "deg") {
        Some(CValue::Num(x)) => Ok(*x),
        _ => Err(bad("basic_angle is not a number under deg")),
    };
    let side = |s: &str| match s {
        "internal" => Ok(FeatureKind::Internal),
        "external" => Ok(FeatureKind::External),
        _ => Err(bad("side is internal or external")),
    };
    Ok(LocRequest {
        run: required("run")?,
        char: required("char")?,
        points: required("points")?,
        true_position_mm: o.get("true_position").map(at).transpose()?,
        direction: o.get("direction").map(|v| three(v).ok_or(bad("direction is not three numbers"))).transpose()?,
        basic_angle_deg: o.get("basic_angle").map(degrees).transpose()?,
        ends_mm: o.get("ends").map(between).transpose()?,
        side: string("side")?.map(side).transpose()?,
        variant: string("variant")?,
    })
}

/// The parameters as an event keeps them, which [`read_request`] reads again.
pub(super) fn request_value(req: &LocRequest<'_>) -> CValue {
    let numbers = |v: V3| CValue::Arr(v.map(CValue::Num).to_vec());
    let mut o = BTreeMap::from([("char", text(req.char)), ("points", text(req.points)), ("run", text(req.run))]);
    o.extend(req.true_position_mm.map(|p| ("true_position", obj([("mm", numbers(p))]))));
    o.extend(req.direction.map(|d| ("direction", numbers(d))));
    o.extend(req.basic_angle_deg.map(|a| ("basic_angle", obj([("deg", CValue::Num(a))]))));
    let ends = |e: [f64; 2]| ("ends", obj([("mm", CValue::Arr(e.map(CValue::Num).to_vec()))]));
    o.extend(req.ends_mm.map(ends));
    o.extend(req.side.map(|s| ("side", text(s.as_str()))));
    o.extend(req.variant.map(|v| ("variant", text(v))));
    CValue::Obj(o.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

/// Runs the MCP tool of a check on raw JSON parameters.
pub fn invoke_mcp(
    results: &ResultStore,
    inp: &EvalInputs<'_>,
    principal: Principal,
    tool: &str,
    raw: &[u8],
) -> Result<Evaluated, EvalError> {
    let of_tool = |c: &Check| c.command().trim_end_matches("@1").replace('.', "_") == tool;
    let check = Check::ALL.into_iter().find(of_tool).ok_or(bad("unknown tool"))?;
    let v = fid_canon::parse_with_limits(raw, MAX_PARAMS_BYTES, MAX_PARAMS_DEPTH).map_err(|e| match e {
        CanonError::InputLimit => bad("params too large or too deep"),
        CanonError::DuplicateKey(_) => bad("duplicate key"),
        _ => bad("params are not valid JSON"),
    })?;
    let CValue::Obj(o) = v else { return Err(bad("params is not an object")) };
    let dry_run = match o.get("dry_run") {
        None => false,
        Some(CValue::Bool(b)) => *b,
        Some(_) => return Err(bad("parameter is not a boolean")),
    };
    eval_for(check, results, inp, principal, &read_request(check, &o)?, dry_run, Purpose::Evaluate)
}

/// The definitions of the four checks.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    Check::ALL.into_iter().map(command_def).collect()
}

fn vector(description: &str, kind: &str, unit: &str) -> CValue {
    let number = obj([("type", text("number")), ("x-quantity", text(kind)), ("x-unit", text(unit))]);
    obj([
        ("description", text(description)),
        ("items", number),
        ("maxItems", CValue::Num(3.0)),
        ("minItems", CValue::Num(3.0)),
        ("type", text("array")),
    ])
}

/// `{"mm": [x, y, z]}`.
fn place(description: &str) -> CValue {
    obj([
        ("additionalProperties", CValue::Bool(false)),
        ("description", text(description)),
        ("properties", obj([("mm", vector("In millimetres.", "length", "mm"))])),
        ("required", CValue::Arr(vec![text("mm")])),
        ("type", text("object")),
    ])
}

/// `{"mm": [from, to]}`.
fn interval(description: &str) -> CValue {
    let mut out = place(description);
    if let CValue::Obj(o) = &mut out {
        if let Some(CValue::Obj(properties)) = o.get_mut("properties") {
            if let Some(CValue::Obj(numbers)) = properties.get_mut("mm") {
                numbers.insert("maxItems".to_owned(), CValue::Num(2.0));
                numbers.insert("minItems".to_owned(), CValue::Num(2.0));
            }
        }
    }
    out
}

fn command_def(check: Check) -> Result<CommandDef, DefError> {
    let strs = |items: &[&str]| CValue::Arr(items.iter().map(|s| text(s)).collect());
    let ty = |t: &str| obj([("type", text(t))]);
    let one_of = |items: &[&str]| obj([("enum", strs(items)), ("type", text("string"))]);
    let name = |d: &str| obj([("description", text(d)), ("pattern", text(ID_PATTERN)), ("type", text("string"))]);
    let object =
        |fields: Vec<(&str, CValue)>| CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
    let mut params = vec![
        ("char", name("The characteristic. Its tolerance frame names the datums.")),
        ("direction", vector("The nominal direction in the axes of the datum reference frame (gdt.build_drf shows them): the normal of a surface, or the direction of an axis. For an orientation the angle to the primary datum is the basic angle, exactly, and this says to which side the feature leans: its heading about the primary datum is used as given, so give it as precisely as the drawing does.", "dimensionless", "1")),
        ("dry_run", ty("boolean")),
        ("ends", interval("Where the feature begins and ends, for an axis: two places in millimetres along the direction of the zone, counted from the origin of the datum reference frame. The axis is judged between them. Without them it is judged between the outermost measured points only, and a decision never says CONFORMS.")),
        ("points", name("The measured points of the toleranced feature: a point set, or a fitted feature with its points.")),
        ("run", name("The inspection run.")),
        ("side", obj([
            ("description", text("Whether the feature is a hole (internal) or a pin (external); needed at a material condition.")),
            ("enum", strs(&["external", "internal"])),
            ("type", text("string")),
        ])),
        ("variant", name("A variant of the rule in place of its default, for example axis_ls_cylinder.")),
    ];
    let mut required = vec!["char", "points", "run"];
    match check {
        Check::Position => {
            params.push(("true_position", place("A point of the true axis in the axes of the datum reference frame, which are the basic dimensions, in millimetres under the key mm. An axis of the frame can point the other way than that of the project: the answer says where they point (frame_axes) and where the measured axis is (axis_at).")));
            required.push("true_position");
        }
        Check::Angularity => {
            let mut angle = measured_schema(&["object"], &["deg"]);
            if let CValue::Obj(o) = &mut angle {
                let says = "The basic angle between the feature and the primary datum, as the drawing has it, from 0 to 90 degrees: in degrees and not in radians, under the key deg.";
                o.insert("description".to_owned(), text(says));
            }
            params.push(("basic_angle", angle));
            required.push("basic_angle");
        }
        Check::Parallelism | Check::Perpendicularity => {}
    }
    let result = vec![
        ("axis_at", place("Where the middle of the measured axis is in the axes of the frame, across from the true position.")),
        ("bonus", measured_schema(&["object"], &["mm"])),
        ("branch", one_of(&["agent", "working"])),
        ("chain", ty("object")),
        ("char", ty("string")),
        ("command", one_of(&[check.command()])),
        ("datum_mobility", ty("object")),
        ("deviation", place("From the true position to the axis, along the axes of the frame.")),
        ("dry_run", ty("boolean")),
        ("evaluation_basis", one_of(&["POINTS"])),
        ("flags", obj([("items", ty("string")), ("type", text("array"))])),
        ("frame", one_of(&["drf"])),
        ("frame_axes", obj([("description", text(crate::drf::build::command::FRAME_AXES)), ("type", text("string"))])),
        ("input_digests", obj([("items", ty("string")), ("type", text("array"))])),
        ("interpretation", ty("string")),
        ("label", ty("string")),
        ("loc", LocPayload::schema()),
        ("points", ty("string")),
        ("run", ty("string")),
        ("schema", one_of(&[RESULT_SCHEMA])),
        ("sign_hint", obj([("description", text("Only when the value is over the tolerance and would be small with another sign of one or more coordinates of the true position: which ones, and why that can be. Nothing was changed.")), ("type", text("string"))])),
        ("tolerance", measured_schema(&["object"], &["mm"])),
        ("unit", one_of(&[UNIT])),
        ("value_si", obj([("pattern", text("^0x[0-9a-f]{16}$")), ("type", text("string"))])),
        ("zone", ty("object")),
    ];
    let always: Vec<&str> = result
        .iter()
        .map(|(k, _)| *k)
        .filter(|k| !["axis_at", "bonus", "deviation", "sign_hint"].contains(k))
        .collect();
    let (title, description, evaluation) = match check {
        Check::Parallelism => ("Evaluate parallelism", "Evaluates the parallelism of a surface or an axis in the datum reference frame of its characteristic.", ORIENT_ALG),
        Check::Perpendicularity => ("Evaluate perpendicularity", "Evaluates the perpendicularity of a surface or an axis in the datum reference frame of its characteristic.", ORIENT_ALG),
        Check::Angularity => ("Evaluate angularity", "Evaluates the angularity of a surface or an axis at a basic angle to the primary datum of its characteristic.", ORIENT_ALG),
        Check::Position => ("Evaluate position", "Evaluates the position of the axis of one hole or pin in the datum reference frame of its characteristic, with the bonus of a material condition apart.", POSITION_ALG),
    };
    let schema = |required: &[&str], properties: Vec<(&str, CValue)>| {
        obj([
            ("additionalProperties", CValue::Bool(false)),
            ("properties", object(properties)),
            ("required", strs(required)),
            ("type", text("object")),
        ])
    };
    CommandDef::from_value(obj([
        ("algorithms", strs(&["fit.cylinder.ls@1.0.0", evaluation])),
        ("cli_bare", CValue::Bool(false)),
        ("description", text(description)),
        ("determinism", text("D3")),
        ("effects", strs(&[check.command()])),
        ("exposure", strs(&["cli", "mcp"])),
        ("fs_effect", text("none")),
        ("human_only", CValue::Bool(false)),
        ("id", text(check.command().trim_end_matches("@1"))),
        ("idempotency", text("none")),
        ("lifecycle", obj([("since", text("2026-12-22")), ("state", text("active"))])),
        ("major", CValue::Num(1.0)),
        ("mcp_projection", text("exposed")),
        ("network", text("none")),
        ("params_schema", schema(&required, params)),
        ("preconditions", CValue::Arr(Vec::new())),
        ("result_schema", schema(&always, result)),
        ("side_effect", text("W2")),
        ("title", text(title)),
        ("undo", text("head_move")),
        ("web", text("available")),
    ]))
}
