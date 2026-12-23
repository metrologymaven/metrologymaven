//! Common manifest construction for native geometry and scan adapters.
use fid_canon::CValue;
use fid_registry::{CommandDef, DefError};

pub fn text(s: &str) -> CValue {
    CValue::Str(s.into())
}
fn strs(s: &[&str]) -> CValue {
    CValue::Arr(s.iter().map(|s| text(s)).collect())
}
pub fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.into(), v)).collect())
}

/// The trailing '?' indicates an optional field. Enum alternatives are separated by '|'.
pub fn schema(fields: &[(&str, &str)]) -> CValue {
    let mut properties = std::collections::BTreeMap::new();
    let mut required = Vec::new();
    for &(key, kind) in fields {
        let name = key.trim_end_matches('?');
        if key == name {
            required.push(name);
        }
        let value = match kind {
            "id" => obj([
                ("type", text("string")),
                ("pattern", text("^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$")),
            ]),
            "entity" => obj([
                ("type", text("string")),
                ("pattern", text("^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$")),
                ("x-ref", text("entity")),
            ]),
            "alignment|active" | "alignment|none" => obj([
                ("type", text("string")),
                ("pattern", text("^(none|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$")),
                (
                    "description",
                    text(if kind == "alignment|active" {
                        "Default: the active alignment of the project. none leaves the points where they were measured."
                    } else {
                        "Applied to the actual only. Default: none, so both scans must come from one setup and share its frame."
                    }),
                ),
            ]),
            "integer" => obj([("type", text(kind)), ("minimum", CValue::Num(0.))]),
            "number" => quantity(name),
            "ids" => obj([("type", text("array")), ("items", obj([("type", text("string"))]))]),
            // A place is typed as `30mm,20mm,20mm`, not as the same flag three times.
            "numbers" => {
                obj([("type", text("array")), ("items", quantity(name)), ("x-ui", obj([("cli_array", text("csv"))]))])
            }
            "chunks" => {
                let chunk = schema(&[("cell", "string"), ("digest", "string")]);
                obj([("type", text("array")), ("items", chunk)])
            }
            k if k.contains('|') => obj([("type", text("string")), ("enum", strs(&k.split('|').collect::<Vec<_>>()))]),
            _ => obj([("type", text(kind))]),
        };
        properties.insert(name.into(), value);
    }
    obj([
        ("type", text("object")),
        ("required", strs(&required)),
        ("properties", CValue::Obj(properties)),
        ("additionalProperties", CValue::Bool(false)),
    ])
}

pub fn definition(
    id: &str,
    title: &str,
    class: &str,
    determinism: &str,
    params: CValue,
    result: CValue,
) -> Result<CommandDef, DefError> {
    let write = class == "W2";
    CommandDef::from_value(obj([
        ("algorithms", strs(&[])),
        ("cli_bare", CValue::Bool(false)),
        ("description", text(title)),
        ("determinism", text(determinism)),
        ("effects", if write { strs(&["ProjectOperation"]) } else { strs(&[]) }),
        ("exposure", strs(&["cli", "mcp"])),
        ("fs_effect", text("none")),
        ("human_only", CValue::Bool(false)),
        ("id", text(id)),
        ("idempotency", text(if write { "none" } else { "natural" })),
        ("lifecycle", obj([("since", text("2026-12-19")), ("state", text("active"))])),
        ("major", CValue::Num(1.)),
        ("mcp_projection", text("exposed")),
        ("network", text("none")),
        ("params_schema", params),
        ("preconditions", strs(&[])),
        ("result_schema", result),
        ("side_effect", text(class)),
        ("title", text(title)),
        ("undo", text(if write { "head_move" } else { "not_undoable" })),
        ("web", text("available")),
    ]))
}

fn quantity(name: &str) -> CValue {
    let (kind, unit) = match name {
        "max_angle" | "max_dihedral" | "rotation_tol" | "theta" => ("angle", "rad"),
        "multiplier"
        | "fraction"
        | "rank_threshold"
        | "min_overlap"
        | "max_invalid_normal_fraction"
        | "min_valid_normal_fraction"
        | "lambda"
        | "mu"
        | "normal"
        | "direction"
        | "uv"
        | "stations"
        | "indices"
        | "rotation" => ("dimensionless", "1"),
        _ => ("length", "m"),
    };
    obj([("type", text("number")), ("x-quantity", text(kind)), ("x-unit", text(unit))])
}
