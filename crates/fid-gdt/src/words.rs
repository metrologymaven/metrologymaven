//! What `--help` and an assistant are told about the parameters of `gdt.*` and `check.*` that their definitions do not
//! describe themselves, and one example for each command. The texts change no calculation. A word in capitals that ends
//! in `_ID` or `_DIGEST` stands for one of the project, and so does one of a list, which has a number.

use fid_canon::CValue;
use fid_registry::{CommandDef, DefError};

const RUN: &str = "The inspection run.";
const VARIANT: &str = "A variant of the rule in place of its default.";
const POINTS: &str = "The measured points: a point set, or a fitted feature with its points.";
const LENGTH_UNIT: &str =
    "The unit of authored_value in the answer, mm if omitted. The value itself does not depend on it.";

/// The description of the parameter `name` of the command `id`.
fn description(id: &str, name: &str) -> Option<&'static str> {
    Some(match (id, name) {
        (_, "run") => RUN,
        (_, "variant") => VARIANT,

        ("check.eval_angle", "a") => {
            "The first element: a line in space, a plane, a cylinder or a cone. A plane counts with its normal, a cylinder and a cone with the axis."
        }
        ("check.eval_angle", "b") => "The second element, as `a`. Give either `b` or `b_axis`.",
        ("check.eval_angle", "b_axis") => {
            "An axis of the project's coordinates in place of the second element. Give either `b` or `b_axis`."
        }
        ("check.eval_angle", "mode") => {
            "acute: from 0 to 90 degrees, whichever way the elements point. full: from 0 to 180 degrees. acute if \
             omitted. With `plane` it has no effect."
        }
        ("check.eval_angle", "plane") => {
            "A plane onto which both directions are projected first. The angle then has a sign, from the first direction to the second about the normal of this plane, and lies between -180 and 180 degrees. Without it the angle is taken in space."
        }
        ("check.eval_angle", "authored_unit") => {
            "The unit of authored_value in the answer, rad if omitted. The angle itself does not depend \
             on it."
        }

        ("check.eval_distance", "a") => {
            "The first element: a point, a circle in space or a sphere with its centre, a line in space, a cylinder or a cone with its axis, or a plane. A circle or a line that was fitted in a plane is not taken. Give `a` and `b`, or `elements`."
        }
        ("check.eval_distance", "b") => {
            "The second element, as `a`. There is no distance here between a line or an axis and a plane."
        }
        ("check.eval_distance", "elements") => "The IDs of the two elements as one list, in place of `a` and `b`.",
        ("check.eval_distance", "measurand") => {
            "Which distance: {\"kind\":\"3d\"} in space; {\"kind\":\"projected\",\"plane\":ID} as seen along the normal of \
             that plane; or {\"kind\":\"component\",\"frame\":ID,\"axis\":\"+X\"} along one axis of a frame, with its sign from \
             the first element to the second. The frame is world or a datum reference frame of the plan, and the axis is \
             +X, -X, +Y, -Y, +Z or -Z."
        }
        ("check.eval_distance" | "check.eval_caliper", "authored_unit") => LENGTH_UNIT,
        ("check.eval_caliper", "direction") => {
            "The direction [x, y, z] along which the extent of the points is taken, in the project's coordinates. It need not have length 1 but cannot be 0, 0, 0, and it has no unit."
        }

        ("check.eval_deviation", "points") => {
            "The measured points: a point set, or a fitted feature with its points. Goes with `nominals`."
        }
        ("check.eval_deviation", "nominals") => {
            "The nominal plane. The nominal point of each measured point is the nearest one of this plane. Goes with \
             `points`."
        }
        ("check.eval_deviation", "feature") => {
            "The measured feature: a point, a circle in space, a sphere, a cylinder or a plane. Goes with `nominal`, in place of `points` and `nominals`."
        }
        ("check.eval_deviation", "nominal") => "The nominal feature, of the same kind as `feature`.",
        ("check.eval_deviation", "frame") => {
            "The frame along whose axes the deviations are given: world for the project's coordinates, or the ID of a \
             datum reference frame of the plan, as gdt.build_drf gives it."
        }

        ("check.eval_roundness", "points") => {
            "The measured points of the whole round surface, from which the rule cuts the sections. The rules of this version do not say how to cut them, so a call with `points` is refused: give `sections`."
        }
        ("check.eval_roundness", "sections") => {
            "The measured sections, each a point set or a fitted feature with its points, with at least 4 points. The points of a section lie nearly in one plane. One section goes in the list too. Give either `points` or `sections`."
        }
        ("check.eval_caliper" | "check.eval_cylindricity" | "check.eval_flatness", "points") => POINTS,
        ("check.eval_straightness", "points") => {
            "The measured points: a point set, or a fitted feature with its points. The rules of this version have none for straightness, so this check gives no value yet."
        }

        ("check.eval_minmax", "values") => {
            "The name of a stored set of values. A project cannot keep one yet."
        }
        ("check.eval_minmax", "statistic") => {
            "min: the smallest of the values. max: the largest. range: the largest less the smallest."
        }
        ("check.eval_scalar", "authored_unit") => {
            "The unit of authored_value in the answer, a unit of length. The value itself does not depend on it."
        }
        ("check.eval_minmax", "authored_unit") => {
            "The unit of authored_value in the answer. It has to be of the kind of the value: a length, an angle or a \
             plain number."
        }
        ("check.eval_scalar", "element") => "The element whose size is checked: a slot.",
        ("check.eval_scalar", "property") => {
            "The size of it. width: the distance of the two sides. length: the distance of the centres of the two round ends, and the whole slot is longer by its width. The characteristic is of the same kind, Length or Width."
        }

        ("gdt.create_characteristic", "characteristic") => {
            "The characteristic: its kind, its definition, which can be empty, and either a tolerance frame (fcf), as in the examples, or for a length or an angle its limits (dimension) and its nominal. A length or an angle stands as text beside its unit, such as {\"text\":\"0.050\",\"unit\":\"mm\"}."
        }
        ("gdt.define_datum", "faces") => {
            "The nominal CAD faces of the datum feature. Without a CAD model it can be left out."
        }
        ("gdt.define_datum", "feature_type") => {
            "The kind of the datum feature. A cylinder needs `side` too."
        }
        ("gdt.define_datum", "label") => "The label of the datum, one to three capital letters such as A.",
        ("gdt.define_datum", "targets") => {
            "The datum targets. A project cannot use them yet, and a call that names one is refused: leave them out."
        }
        ("gdt.get_drf", "id") => "The ID of the datum reference frame, as gdt.build_drf gives it.",
        _ => return None,
    })
}

/// A call of the command `id` with what it needs at least, or with what most calls of it have.
fn example(id: &str) -> Option<&'static str> {
    Some(match id {
        "check.decide_result" | "check.record_decision" => {
            r#"{"basis":"calibration certificate 4711","char":"CHAR_ID","coverage_factor":2,"expanded_uncertainty":{"mm":0.004},"point_error":{"mm":0.002},"point_error_basis":"test certificate of the machine","rule":"dr:guard-band(r=1)@1","run":"RUN_ID","uncertainty_of":"this_value"}"#
        }
        "check.eval_angle" => r#"{"a":"FACE_ID","b":"OTHER_FACE_ID","char":"CHAR_ID","run":"RUN_ID"}"#,
        "check.eval_angularity" => r#"{"basic_angle":{"deg":30},"char":"CHAR_ID","points":"POINTS_ID","run":"RUN_ID"}"#,
        "check.eval_caliper" => r#"{"char":"CHAR_ID","direction":[1,0,0],"points":"POINTS_ID","run":"RUN_ID"}"#,
        "check.eval_cylindricity"
        | "check.eval_flatness"
        | "check.eval_straightness"
        | "check.eval_parallelism"
        | "check.eval_perpendicularity" => r#"{"char":"CHAR_ID","points":"POINTS_ID","run":"RUN_ID"}"#,
        "check.eval_deviation" => {
            r#"{"char":"CHAR_ID","frame":"world","nominals":"NOMINAL_PLANE_ID","points":"POINTS_ID","run":"RUN_ID"}"#
        }
        "check.eval_diameter" | "check.eval_radius" => r#"{"char":"CHAR_ID","feature":"FEATURE_ID","run":"RUN_ID"}"#,
        "check.eval_distance" => {
            r#"{"a":"FACE_ID","b":"OTHER_FACE_ID","char":"CHAR_ID","measurand":{"kind":"3d"},"run":"RUN_ID"}"#
        }
        "check.eval_minmax" => {
            r#"{"authored_unit":"mm","char":"CHAR_ID","run":"RUN_ID","statistic":"range","values":"VALUES_ID"}"#
        }
        "check.eval_position" => {
            r#"{"char":"CHAR_ID","points":"POINTS_ID","run":"RUN_ID","true_position":{"mm":[20,15,0]}}"#
        }
        "check.eval_roundness" => {
            r#"{"char":"CHAR_ID","run":"RUN_ID","sections":["SECTION_1","SECTION_2","SECTION_3"]}"#
        }
        "check.eval_scalar" => {
            r#"{"authored_unit":"mm","char":"CHAR_ID","element":"SLOT_ID","property":"width","run":"RUN_ID"}"#
        }
        "gdt.adopt_rules" => r#"{"table_digest":"RULES_DIGEST"}"#,
        "gdt.build_drf" => r#"{"char":"CHAR_ID","datums":["A","B","C"]}"#,
        "gdt.define_datum" => r#"{"direction":[0,0,1],"feature":"FEATURE_ID","feature_type":"plane","label":"A"}"#,
        "gdt.edit_characteristic" => {
            r#"{"char":"CHAR_ID","set":[{"path":"fcf/segments/0/tolerance","value":{"text":"0.050","unit":"mm"}}]}"#
        }
        "gdt.export_rule_status" => r#"{"out":"root:out/rules.json"}"#,
        "gdt.get_dmt_row" => r#"{"key":"dmt:asme/flatness/none@1"}"#,
        "gdt.get_drf" => r#"{"id":"FRAME_DIGEST"}"#,
        "gdt.get_result" => r#"{"char":"CHAR_ID","run":"RUN_ID"}"#,
        "gdt.list_characteristics" => r#"{"plan":"PLAN_ID"}"#,
        "gdt.list_results" => r#"{"run":"RUN_ID"}"#,
        "gdt.resolve_chain" => r#"{"char":"CHAR_ID","characteristic":"flatness"}"#,
        "gdt.set_governing_spec" => r#"{"accept_rules":true,"char":"CHAR_ID"}"#,
        "gdt.set_plan_spec" => r#"{"accept_rules":true,"plan":"PLAN_ID"}"#,
        "gdt.show_rules" => "{}",
        _ => return None,
    })
}

/// The definition with the texts of this module where it has none of its own.
pub(crate) fn told(mut def: CommandDef) -> Result<CommandDef, DefError> {
    let id = def.id.clone();
    if let CValue::Obj(schema) = &mut def.params_schema {
        if let Some(CValue::Obj(properties)) = schema.get_mut("properties") {
            for (name, property) in properties {
                let CValue::Obj(property) = property else { continue };
                if let (false, Some(says)) = (property.contains_key("description"), description(&id, name)) {
                    property.insert("description".to_owned(), CValue::Str(says.to_owned()));
                }
            }
        }
        if schema.contains_key("examples") {
            return Ok(def);
        }
    }
    match example(&id) {
        Some(call) => def.with_example(call),
        None => Ok(def),
    }
}
