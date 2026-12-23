//! Declarations for viewer-only operations. The registry collector must not
//! link a GPU device, renderer or preview payload type.
use crate::interaction::told;
use fid_canon::CValue as V;
use fid_registry::{CommandDef, DefError};

fn s(t: &str) -> V {
    V::Str(t.into())
}
fn list(a: &[&str]) -> V {
    V::Arr(a.iter().map(|x| s(x)).collect())
}
fn obj<const N: usize>(fields: [(&str, V); N]) -> V {
    V::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}
fn ty(t: &str) -> V {
    obj([("type", s(t))])
}
fn rec<const N: usize>(names: &[&str], fields: [(&str, V); N]) -> V {
    obj([
        ("type", s("object")),
        ("required", list(names)),
        ("properties", obj(fields)),
        ("additionalProperties", V::Bool(false)),
    ])
}

fn def(id: &str, title: &str, write: bool, params: V, result: V) -> Result<CommandDef, DefError> {
    CommandDef::from_value(obj([
        ("id", s(id)),
        ("major", V::Num(1.)),
        ("title", s(title)),
        ("description", s(title)),
        ("determinism", s(if write { "D0" } else { "N" })),
        ("side_effect", s(if write { "W2" } else { "R1" })),
        ("idempotency", s(if write { "none" } else { "natural" })),
        ("undo", s(if write { "head_move" } else { "not_undoable" })),
        ("effects", if write { list(&["ProjectOperation"]) } else { list(&[]) }),
        ("algorithms", list(&[])),
        ("preconditions", list(&[])),
        ("exposure", list(&["cli", "mcp"])),
        ("mcp_projection", s("exposed")),
        ("human_only", V::Bool(false)),
        ("cli_bare", V::Bool(false)),
        ("network", s("none")),
        ("web", s("available")),
        ("fs_effect", s("none")),
        ("params_schema", params),
        ("result_schema", result),
        ("lifecycle", obj([("since", s("2026-12-19")), ("state", s("active"))])),
    ]))
}
pub fn preview() -> Result<Vec<CommandDef>, DefError> {
    let quantity = |kind: &str, unit: &str| obj([("type", s("number")), ("x-quantity", s(kind)), ("x-unit", s(unit))]);
    let parameters = rec(
        &["actual", "nominal", "alignment", "method", "max_distance", "max_angle"],
        [
            ("actual", ty("string")),
            ("nominal", ty("string")),
            ("alignment", ty("string")),
            ("method", obj([("type", s("string")), ("enum", list(&["normal", "shortest"]))])),
            ("max_distance", quantity("length", "m")),
            ("max_angle", quantity("angle", "rad")),
            ("max_points", ty("integer")),
            ("mode", obj([("type", s("string")), ("enum", list(&["readback_field", "gpu_display"]))])),
        ],
    );
    let result = rec(
        &["preview", "badge", "values", "status", "params", "actual_digest", "nominal_digest", "alignment"],
        [
            ("preview", obj([("type", s("boolean")), ("const", V::Bool(true))])),
            ("badge", ty("string")),
            ("values", obj([("type", s("array")), ("items", quantity("length", "m"))])),
            ("status", ty("array")),
            ("params", ty("object")),
            ("actual_digest", ty("string")),
            ("nominal_digest", ty("string")),
            ("alignment", ty("object")),
            ("attention", ty("array")),
        ],
    );
    let resident = rec(
        &["preview", "badge", "point_count", "alignment"],
        [
            ("preview", obj([("type", s("boolean")), ("const", V::Bool(true))])),
            ("badge", ty("string")),
            ("point_count", ty("integer")),
            ("alignment", ty("object")),
            ("attention", ty("array")),
        ],
    );
    let result = obj([("type", s("object")), ("oneOf", V::Arr(vec![result, resident]))]);
    Ok(vec![def("compare.surface_preview", "Preview surface deviations for display only", false, parameters, result)?])
}
const SPEC: &str =
    "The colour map: mode (stepped or continuous), edges_m (the edges between the colours, rising, each a \
    decimal text in metres, such as \"0.0005\" for 0.5 mm, whatever display_unit says), display_unit (the unit of \
    the legend), palette (its id and version), out_of_range (clamp_hatch, transparent or neutral) and, if \
    wanted, uncertainty_bands.";

pub fn colormap() -> Result<Vec<CommandDef>, DefError> {
    Ok(vec![def(
        "view.set_colormap",
        "Set a field colour map",
        true,
        rec(
            &["field", "spec"],
            [
                ("field", told("UUID of the deviation field whose colours are set.", ty("string"))),
                ("spec", told(SPEC, ty("object"))),
            ],
        ),
        rec(
            &["spec_id", "digest"],
            [
                ("spec_id", ty("string")),
                ("digest", ty("string")),
                ("attention", obj([("type", s("array")), ("items", ty("string"))])),
            ],
        ),
    )?])
}
