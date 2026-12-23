//! Registry definitions of `gdt.create_characteristic@1` and `gdt.edit_characteristic@1`. The
//! schemas of the characteristic come from the model itself.

use super::patch::{MAX_FIELDS, MAX_PATH_BYTES};
use super::{CREATE_COMMAND, EDIT_COMMAND};
use crate::chars::dprof::Branch;
use crate::chars::model::{Characteristic, CharacteristicInput, Defs, Wire};
use fid_canon::CValue;
use fid_registry::{CommandDef, DefError};

const LIFECYCLE_SINCE: &str = "2026-12-13";
const UUID_PATTERN: &str = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$";
const PLAN_PATTERN: &str = "^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$";

fn text(t: &str) -> CValue {
    CValue::Str(t.to_owned())
}

fn num(n: usize) -> CValue {
    CValue::Num(n as f64)
}

fn obj<const N: usize>(items: [(&str, CValue); N]) -> CValue {
    CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn strs(items: &[&str]) -> CValue {
    CValue::Arr(items.iter().map(|t| text(t)).collect())
}

fn pattern(pattern: &str, description: &str) -> CValue {
    obj([("type", text("string")), ("pattern", text(pattern)), ("description", text(description))])
}

fn object(required: &[&str], properties: CValue, defs: Defs) -> CValue {
    let schema = obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(required)),
        ("properties", properties),
    ]);
    match schema {
        CValue::Obj(mut m) if !defs.is_empty() => {
            m.insert("$defs".to_owned(), CValue::Obj(defs));
            CValue::Obj(m)
        }
        other => other,
    }
}

fn result_members(defs: &mut Defs) -> [(&'static str, CValue); 3] {
    let branches = [Branch::Agent, Branch::Working].map(Branch::as_str);
    [
        ("branch", obj([("type", text("string")), ("enum", strs(&branches))])),
        ("characteristic", Characteristic::schema(defs)),
        ("dry_run", obj([("type", text("boolean"))])),
    ]
}

struct Command {
    id: &'static str,
    title: &'static str,
    description: &'static str,
    params: CValue,
    result: CValue,
}

fn def(c: Command) -> Result<CommandDef, DefError> {
    CommandDef::from_value(obj([
        ("id", text(c.id.split('@').next().unwrap_or(c.id))),
        ("major", num(1)),
        ("title", text(c.title)),
        ("description", text(c.description)),
        ("params_schema", c.params),
        ("result_schema", c.result),
        ("side_effect", text("W2")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("none")),
        ("fs_effect", text("none")),
        ("undo", text("head_move")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", strs(&[c.id])),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}

/// Parallelism to a datum, and the position of a hole in the frame of three datums, as a caller writes them. The
/// parts of a feature control frame are too many to find in the schema.
fn examples() -> CValue {
    let datum = |label: &str, rank: &str| {
        let datum = obj([("component", text("ACTUAL")), ("label", text(label)), ("material", text("NONE"))]);
        obj([("datum", obj([("datum", datum)])), ("precedence", obj([("known", text(rank))]))])
    };
    let example = |symbol: &str, tolerance: &str, zone: &str, datums: Vec<CValue>| {
        let segment = obj([
            ("datums", CValue::Arr(datums)),
            ("material", text("NONE")),
            ("tolerance", obj([("text", text(tolerance)), ("unit", text("mm"))])),
            ("zone_shape", obj([(zone, obj([]))])),
        ]);
        let frame = obj([("segments", CValue::Arr(vec![segment])), ("symbol", text(symbol))]);
        let characteristic = obj([("definition", obj([])), ("fcf", frame), ("kind", obj([("qif", text(symbol))]))]);
        obj([("characteristic", characteristic), ("plan", text("PLAN_ID"))])
    };
    let [a, b, c] = [("A", "PRIMARY"), ("B", "SECONDARY"), ("C", "TERTIARY")].map(|(l, r)| datum(l, r));
    let parallelism = example("Parallelism", "0.050", "planar", vec![a.clone()]);
    CValue::Arr(vec![parallelism, example("Position", "0.10", "diametrical", vec![a, b, c])])
}

/// `gdt.create_characteristic@1` and `gdt.edit_characteristic@1`, both W2.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let mut defs = Defs::new();
    let characteristic = CharacteristicInput::schema(&mut defs);
    let mut create_params = object(
        &["characteristic", "plan"],
        obj([
            ("characteristic", characteristic),
            ("plan", pattern(PLAN_PATTERN, "The plan the characteristic is added to.")),
            ("qpid", pattern(UUID_PATTERN, "The QPId of an imported characteristic. Leave it out to get a new one.")),
        ]),
        defs,
    );
    if let CValue::Obj(o) = &mut create_params {
        o.insert("examples".to_owned(), examples());
    }
    let mut defs = Defs::new();
    let [branch, characteristic, dry_run] = result_members(&mut defs);
    let spec = obj([
        ("type", strs(&["object", "null"])),
        ("description", text("The governing spec handed down by the plan or the tenant; null if neither has one.")),
    ]);
    let plan = obj([("type", text("string"))]);
    let create_result = object(
        &["branch", "characteristic", "dry_run", "governing_spec", "plan"],
        obj([branch, characteristic, dry_run, ("governing_spec", spec), ("plan", plan)]),
        defs,
    );

    let field = object(
        &["path", "value"],
        obj([
            (
                "path",
                obj([
                    ("type", text("string")),
                    ("minLength", num(1)),
                    ("maxLength", num(MAX_PATH_BYTES)),
                    ("description", text("Field of the characteristic, for example fcf/segments/0/tolerance.")),
                ]),
            ),
            (
                "value",
                obj([(
                    "description",
                    text("The new value in the characteristic's JSON form; null removes the field."),
                )]),
            ),
        ]),
        Defs::new(),
    );
    let set = obj([
        ("type", text("array")),
        ("items", field),
        ("minItems", num(1)),
        ("maxItems", num(MAX_FIELDS)),
        ("description", text("The fields to set, in order. The characteristic is checked once, after the last.")),
    ]);
    let edit_params = object(
        &["char", "set"],
        obj([("char", pattern(UUID_PATTERN, "The characteristic to edit.")), ("set", set)]),
        Defs::new(),
    );
    let mut defs = Defs::new();
    let members = result_members(&mut defs);
    let edit_result = object(&["branch", "characteristic", "dry_run"], obj(members), defs);

    Ok(vec![
        def(Command {
            id: CREATE_COMMAND,
            title: "Create a characteristic",
            description: "Adds a characteristic, with its tolerance frame or limits, to a plan. It gets a new identity unless an imported one is given, and the governing spec of the plan or the tenant.",
            params: create_params,
            result: create_result,
        })?,
        def(Command {
            id: EDIT_COMMAND,
            title: "Edit a characteristic",
            description: "Sets or removes fields of a characteristic. Its identity stays the same.",
            params: edit_params,
            result: edit_result,
        })?,
    ])
}
