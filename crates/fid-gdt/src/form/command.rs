//! CLI, MCP and registry [`CommandDef`]s of the form checks.
//!
//! CLI: `fid check eval-flatness --run <R> --char <C> --points <P> [--variant <V>] [--dry-run]
//! [--json]`, and `fid check eval-cylindricity`, `fid check eval-roundness` and
//! `fid check eval-straightness` with the same options; for roundness `--sections <P,P,...>` can take
//! the place of `--points`. MCP parameters: `{"run": .., "char": .., "points": .., "variant": ..,
//! "dry_run": ..}` (the last two optional), and for roundness `"sections": [..]` in place of
//! `"points"`. Cylindricity takes `"near": [0, 0, 1]`, on the command line `--near 0,0,1`: about where the axis points. Both build the same parameter object.

use super::event::section_names;
use super::{eval_for, obj, Check, EvalError, EvalInputs, Evaluated, FormInput, FormRequest, RESULT_SCHEMA, UNIT};
use crate::chars::record::ResultStore;
use crate::dim::radial::{near_arg, near_of, near_result_schema, near_schema, NEAR_BAD};
use crate::dmt_flow::status::Purpose;
use fid_canon::{CValue, CanonError};
use fid_gps::form::round::MAX_SECTIONS;
use fid_io_reg::Principal;
use fid_registry::def::{CommandDef, DefError};
use std::collections::BTreeMap;

/// CLI subcommand of `fid check` for flatness.
pub const EVAL_FLATNESS_CLI: &str = "eval-flatness";
/// MCP tool name for flatness.
pub const EVAL_FLATNESS_MCP: &str = "check_eval_flatness";
/// CLI subcommand of `fid check` for roundness.
pub const EVAL_ROUNDNESS_CLI: &str = "eval-roundness";
/// MCP tool name for roundness.
pub const EVAL_ROUNDNESS_MCP: &str = "check_eval_roundness";
/// CLI subcommand of `fid check` for cylindricity.
pub const EVAL_CYLINDRICITY_CLI: &str = "eval-cylindricity";
/// MCP tool name for cylindricity.
pub const EVAL_CYLINDRICITY_MCP: &str = "check_eval_cylindricity";
/// CLI subcommand of `fid check` for straightness.
pub const EVAL_STRAIGHTNESS_CLI: &str = "eval-straightness";
/// MCP tool name for straightness.
pub const EVAL_STRAIGHTNESS_MCP: &str = "check_eval_straightness";

/// Room for [`MAX_SECTIONS`] names of 128 bytes.
const MAX_PARAMS_BYTES: usize = 64 * 1024;
const MAX_PARAMS_DEPTH: usize = 3;
const MAX_CLI_ARGS: usize = 16;
const ID_PATTERN: &str = "^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$";

fn bad(reason: &'static str) -> EvalError {
    EvalError::BadParams { reason }
}

fn dispatch(
    check: Check,
    results: &ResultStore,
    inp: &EvalInputs<'_>,
    principal: Principal,
    o: &BTreeMap<String, CValue>,
) -> Result<Evaluated, EvalError> {
    let known = |k: &str| {
        matches!(k, "run" | "char" | "points" | "variant" | "dry_run")
            || (check == Check::Roundness && k == "sections")
            || (check == Check::Cylindricity && k == "near")
    };
    if !o.keys().all(|k| known(k)) {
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
    let input = match (text("points")?, o.get("sections")) {
        (Some(name), None) => FormInput::Points(name),
        (None, Some(v)) => FormInput::Sections(section_names(v).ok_or(bad("sections is not a list of strings"))?),
        (Some(_), Some(_)) => return Err(bad("points and sections exclude each other")),
        (None, None) => return Err(bad("missing required parameter")),
    };
    let near = near_of(o.get("near")).ok_or(bad(NEAR_BAD))?;
    let req = FormRequest { run: required("run")?, char: required("char")?, input, variant: text("variant")?, near };
    eval_for(check, results, inp, principal, &req, dry_run, Purpose::Evaluate)
}

/// Runs the MCP tool of a form check on raw JSON parameters.
pub fn invoke_mcp(
    results: &ResultStore,
    inp: &EvalInputs<'_>,
    principal: Principal,
    tool: &str,
    raw: &[u8],
) -> Result<Evaluated, EvalError> {
    let check = match tool {
        EVAL_FLATNESS_MCP => Check::Flatness,
        EVAL_ROUNDNESS_MCP => Check::Roundness,
        EVAL_CYLINDRICITY_MCP => Check::Cylindricity,
        EVAL_STRAIGHTNESS_MCP => Check::Straightness,
        _ => return Err(bad("unknown tool")),
    };
    let v = fid_canon::parse_with_limits(raw, MAX_PARAMS_BYTES, MAX_PARAMS_DEPTH).map_err(|e| match e {
        CanonError::InputLimit => bad("params too large or too deep"),
        CanonError::DuplicateKey(_) => bad("duplicate key"),
        _ => bad("params are not valid JSON"),
    })?;
    let CValue::Obj(o) = v else { return Err(bad("params is not an object")) };
    dispatch(check, results, inp, principal, &o)
}

/// Runs the CLI subcommand of `fid check` of a form check.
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
    let check = match *sub {
        EVAL_FLATNESS_CLI => Check::Flatness,
        EVAL_ROUNDNESS_CLI => Check::Roundness,
        EVAL_CYLINDRICITY_CLI => Check::Cylindricity,
        EVAL_STRAIGHTNESS_CLI => Check::Straightness,
        _ => return Err(bad("unknown subcommand")),
    };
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
            "--near" if check == Check::Cylindricity => {
                let value = it.next().ok_or(bad("option needs a value"))?;
                ("near", near_arg(value).ok_or(bad(NEAR_BAD))?)
            }
            "--sections" if check == Check::Roundness => {
                let names = it.next().ok_or(bad("option needs a value"))?.split(',');
                // One more than allowed is enough to refuse the list.
                let names = names.take(MAX_SECTIONS + 1).map(|n| CValue::Str(n.to_owned()));
                ("sections", CValue::Arr(names.collect()))
            }
            s if s.starts_with('-') => return Err(bad("unknown option")),
            _ => return Err(bad("unexpected argument")),
        };
        if o.insert(key.to_owned(), value).is_some() {
            return Err(bad("repeated option"));
        }
    }
    dispatch(check, results, inp, principal, &o)
}

/// Returns the validated [`CommandDef`] of `check.eval_flatness@1`.
pub fn flatness_command_def() -> Result<CommandDef, DefError> {
    command_def(
        Check::Flatness,
        "check.eval_flatness",
        "Evaluate flatness",
        "Evaluates the flatness of a measured point set against the reference plane the operator chain names.",
        &["fit.plane.ls@1.0.0", "fit.plane.mz@1.0.0"],
    )
}

/// Returns the validated [`CommandDef`] of `check.eval_roundness@1`.
pub fn roundness_command_def() -> Result<CommandDef, DefError> {
    command_def(
        Check::Roundness,
        "check.eval_roundness",
        "Evaluate roundness",
        "Evaluates the roundness of cross-sections, given as point sets or cut from one point set as the operator \
         chain says, against the reference circle the chain names. The value is that of the worst section.",
        &["fit.circle2.ls@1.0.0", "fit.circle2d.mz_vor@1.0.0", "fit.cylinder.ls@1.0.0"],
    )
}

/// Returns the validated [`CommandDef`] of `check.eval_cylindricity@1`.
pub fn cylindricity_command_def() -> Result<CommandDef, DefError> {
    command_def(
        Check::Cylindricity,
        "check.eval_cylindricity",
        "Evaluate cylindricity",
        "Evaluates the cylindricity of a measured point set against the reference cylinder the operator chain names.",
        &["fit.cylinder.ls@1.0.0", "fit.cylinder.mz@1.0.0"],
    )
}

/// Returns the validated [`CommandDef`] of `check.eval_straightness@1`.
pub fn straightness_command_def() -> Result<CommandDef, DefError> {
    command_def(
        Check::Straightness,
        "check.eval_straightness",
        "Evaluate straightness",
        "Evaluates the straightness of the line elements that the operator chain cuts from a measured point set. \
         The value is that of the worst element.",
        &["fit.line2.ls@1.0.0", "fit.line2.mz@1.0.0"],
    )
}

fn command_def(
    check: Check,
    id: &str,
    title: &str,
    description: &str,
    algorithms: &[&str],
) -> Result<CommandDef, DefError> {
    let text = |s: &str| CValue::Str(s.to_owned());
    let strs = |items: &[&str]| CValue::Arr(items.iter().map(|s| text(s)).collect());
    let ty = |t: &str| obj([("type", text(t))]);
    let one_of = |items: &[&str]| obj([("enum", strs(items)), ("type", text("string"))]);
    let name = || obj([("pattern", text(ID_PATTERN)), ("type", text("string"))]);
    let roundness = check == Check::Roundness;
    let count = |n: usize| CValue::Num(n as f64);
    let sections = || {
        obj([
            ("items", name()),
            ("maxItems", count(MAX_SECTIONS)),
            ("minItems", count(1)),
            ("type", text("array")),
            ("uniqueItems", CValue::Bool(true)),
        ])
    };
    let mut params =
        vec![("char", name()), ("dry_run", ty("boolean")), ("points", name()), ("run", name()), ("variant", name())];
    let cylindricity = check == Check::Cylindricity;
    if cylindricity {
        params.push(("near", near_schema()));
    }
    let mut params_schema = vec![("additionalProperties", CValue::Bool(false)), ("type", text("object"))];
    if roundness {
        params.push(("sections", sections()));
        let either = ["points", "sections"].map(|k| obj([("required", strs(&[k]))]));
        params_schema.extend([("oneOf", CValue::Arr(either.to_vec())), ("required", strs(&["char", "run"]))]);
    } else {
        params_schema.push(("required", strs(&["char", "points", "run"])));
    }
    let object =
        |fields: Vec<(&str, CValue)>| CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
    params_schema.push(("properties", object(params)));
    let mut result = vec![
        ("branch", one_of(&["agent", "working"])),
        ("chain", ty("object")),
        ("char", name()),
        ("command", one_of(&[check.command()])),
        ("dry_run", ty("boolean")),
        ("evaluation_basis", one_of(&["POINTS"])),
        ("form", ty("object")),
        ("input_digests", obj([("items", ty("string")), ("type", text("array"))])),
        ("interpretation", ty("string")),
        ("label", ty("string")),
        ("points", name()),
        ("run", name()),
        ("schema", one_of(&[RESULT_SCHEMA])),
        ("unit", one_of(&[UNIT])),
        ("value_si", obj([("pattern", text("^0x[0-9a-f]{16}$")), ("type", text("string"))])),
    ];
    let names: Vec<&str> = result.iter().map(|(k, _)| *k).filter(|k| !(roundness && *k == "points")).collect();
    let required = strs(&names);
    if roundness {
        result.push(("sections", sections()));
    }
    if cylindricity {
        result.push(("near", near_result_schema()));
    }
    let result_schema = obj([
        ("additionalProperties", CValue::Bool(false)),
        ("required", required),
        ("properties", object(result)),
        ("type", text("object")),
    ]);
    CommandDef::from_value(obj([
        ("algorithms", strs(algorithms)),
        ("cli_bare", CValue::Bool(false)),
        ("description", text(description)),
        ("determinism", text("D0")),
        ("effects", strs(&[check.command()])),
        ("exposure", strs(&["cli", "mcp"])),
        ("fs_effect", text("none")),
        ("human_only", CValue::Bool(false)),
        ("id", text(id)),
        ("idempotency", text("none")),
        ("lifecycle", obj([("since", text("2026-12-22")), ("state", text("active"))])),
        ("major", CValue::Num(1.0)),
        ("mcp_projection", text("exposed")),
        ("network", text("none")),
        ("params_schema", object(params_schema)),
        ("preconditions", CValue::Arr(Vec::new())),
        ("result_schema", result_schema),
        ("side_effect", text("W2")),
        ("title", text(title)),
        ("undo", text("head_move")),
        ("web", text("available")),
    ]))
}
