//! CLI, MCP and registry [`CommandDef`] of `check.eval_flatness@1`.
//!
//! CLI: `fid check eval-flatness --run <R> --char <C> --points <P> [--variant <V>] [--dry-run]
//! [--json]`. MCP parameters: `{"run": .., "char": .., "points": .., "variant": ..,
//! "dry_run": ..}` (the last two optional). Both build the same parameter object.

use super::{
    eval_flatness, obj, EvalError, EvalInputs, Evaluated, FormRequest, EVAL_FLATNESS_COMMAND, RESULT_SCHEMA, UNIT,
};
use crate::chars::record::ResultStore;
use fid_canon::{CValue, CanonError};
use fid_io_reg::Principal;
use fid_registry::def::{CommandDef, DefError};
use std::collections::BTreeMap;

/// CLI subcommand of `fid check`.
pub const EVAL_FLATNESS_CLI: &str = "eval-flatness";
/// MCP tool name.
pub const EVAL_FLATNESS_MCP: &str = "check_eval_flatness";

const MAX_PARAMS_BYTES: usize = 4 * 1024;
const MAX_PARAMS_DEPTH: usize = 2;
const MAX_CLI_ARGS: usize = 16;
const ID_PATTERN: &str = "^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$";

fn bad(reason: &'static str) -> EvalError {
    EvalError::BadParams { reason }
}

fn dispatch(
    results: &ResultStore,
    inp: &EvalInputs<'_>,
    principal: Principal,
    o: &BTreeMap<String, CValue>,
) -> Result<Evaluated, EvalError> {
    if o.keys().any(|k| !matches!(k.as_str(), "run" | "char" | "points" | "variant" | "dry_run")) {
        return Err(bad("unknown parameter"));
    }
    let text = |k: &str| match o.get(k) {
        None => Ok(None),
        Some(CValue::Str(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(bad("parameter is not a string")),
    };
    let required = |k: &str| text(k)?.ok_or(bad("missing required parameter"));
    let dry_run = match o.get("dry_run") {
        None => false,
        Some(CValue::Bool(b)) => *b,
        Some(_) => return Err(bad("parameter is not a boolean")),
    };
    let req = FormRequest {
        run: required("run")?,
        char: required("char")?,
        points: required("points")?,
        variant: text("variant")?,
    };
    eval_flatness(results, inp, principal, &req, dry_run)
}

/// Runs the MCP tool `check_eval_flatness` on raw JSON parameters.
pub fn invoke_mcp(
    results: &ResultStore,
    inp: &EvalInputs<'_>,
    principal: Principal,
    tool: &str,
    raw: &[u8],
) -> Result<Evaluated, EvalError> {
    if tool != EVAL_FLATNESS_MCP {
        return Err(bad("unknown tool"));
    }
    let v = fid_canon::parse_with_limits(raw, MAX_PARAMS_BYTES, MAX_PARAMS_DEPTH).map_err(|e| match e {
        CanonError::InputLimit => bad("params too large or too deep"),
        CanonError::DuplicateKey(_) => bad("duplicate key"),
        _ => bad("params are not valid JSON"),
    })?;
    let CValue::Obj(o) = v else { return Err(bad("params is not an object")) };
    dispatch(results, inp, principal, &o)
}

/// Runs the CLI `fid check eval-flatness`.
pub fn invoke_cli(
    results: &ResultStore,
    inp: &EvalInputs<'_>,
    principal: Principal,
    args: &[&str],
) -> Result<Evaluated, EvalError> {
    if args.len() > MAX_CLI_ARGS {
        return Err(bad("too many arguments"));
    }
    let (sub, rest) = args.split_first().ok_or(bad("missing subcommand"))?;
    if *sub != EVAL_FLATNESS_CLI {
        return Err(bad("unknown subcommand"));
    }
    let mut o = BTreeMap::new();
    let mut json = false;
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        let (key, value) = match *arg {
            "--json" if !json => {
                json = true;
                continue;
            }
            "--json" => return Err(bad("repeated option")),
            "--dry-run" => ("dry_run", CValue::Bool(true)),
            "--run" | "--char" | "--points" | "--variant" => {
                let value = it.next().ok_or(bad("option needs a value"))?;
                (arg.trim_start_matches('-'), CValue::Str((*value).to_owned()))
            }
            s if s.starts_with('-') => return Err(bad("unknown option")),
            _ => return Err(bad("unexpected argument")),
        };
        if o.insert(key.to_owned(), value).is_some() {
            return Err(bad("repeated option"));
        }
    }
    dispatch(results, inp, principal, &o)
}

/// Returns the validated [`CommandDef`] of `check.eval_flatness@1`.
pub fn flatness_command_def() -> Result<CommandDef, DefError> {
    let text = |s: &str| CValue::Str(s.to_owned());
    let strs = |items: &[&str]| CValue::Arr(items.iter().map(|s| text(s)).collect());
    let ty = |t: &str| obj([("type", text(t))]);
    let one_of = |items: &[&str]| obj([("enum", strs(items)), ("type", text("string"))]);
    let id = || obj([("pattern", text(ID_PATTERN)), ("type", text("string"))]);
    let params_schema = obj([
        ("additionalProperties", CValue::Bool(false)),
        (
            "properties",
            obj([("char", id()), ("dry_run", ty("boolean")), ("points", id()), ("run", id()), ("variant", id())]),
        ),
        ("required", strs(&["char", "points", "run"])),
        ("type", text("object")),
    ]);
    let result = [
        ("branch", one_of(&["agent", "working"])),
        ("chain", ty("object")),
        ("char", id()),
        ("command", one_of(&[EVAL_FLATNESS_COMMAND])),
        ("dry_run", ty("boolean")),
        ("evaluation_basis", one_of(&["POINTS"])),
        ("form", ty("object")),
        ("input_digests", obj([("items", ty("string")), ("type", text("array"))])),
        ("interpretation", ty("string")),
        ("label", ty("string")),
        ("points", id()),
        ("run", id()),
        ("schema", one_of(&[RESULT_SCHEMA])),
        ("unit", one_of(&[UNIT])),
        ("value_si", obj([("pattern", text("^0x[0-9a-f]{16}$")), ("type", text("string"))])),
    ];
    let names: Vec<&str> = result.iter().map(|(k, _)| *k).collect();
    let result_schema = obj([
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(&names)),
        ("properties", obj(result)),
        ("type", text("object")),
    ]);
    CommandDef::from_value(obj([
        ("algorithms", strs(&["fit.plane.ls@1.0.0", "fit.plane.mz@1.0.0"])),
        ("cli_bare", CValue::Bool(false)),
        (
            "description",
            text(
                "Evaluates the flatness of a measured point set against the reference plane the operator chain names.",
            ),
        ),
        ("determinism", text("D0")),
        ("effects", strs(&[EVAL_FLATNESS_COMMAND])),
        ("exposure", strs(&["cli", "mcp"])),
        ("fs_effect", text("none")),
        ("human_only", CValue::Bool(false)),
        ("id", text("check.eval_flatness")),
        ("idempotency", text("none")),
        ("lifecycle", obj([("since", text("0.1.0")), ("state", text("active"))])),
        ("major", CValue::Num(1.0)),
        ("mcp_projection", text("exposed")),
        ("network", text("none")),
        ("params_schema", params_schema),
        ("preconditions", CValue::Arr(Vec::new())),
        ("result_schema", result_schema),
        ("side_effect", text("W2")),
        ("title", text("Evaluate flatness")),
        ("undo", text("head_move")),
        ("web", text("available")),
    ]))
}
