//! `gdt.set_plan_spec@1` (D-071): the governing spec that new characteristics of a plan take over,
//! and that the datum labels of the plan are read with. [`SpecState::set_plan_default`] holds the
//! rules; this is its command, event and replay. The definition of `gdt.set_governing_spec@1` is here too, because
//! both take the same spec.

use super::state::{requested, SetRequest};
use super::types::{dialect_wire, opt_cvalue, GoverningSpec, PlanId, MAX_STANDARDS};
use super::{SpecError, SpecState, SET_COMMAND};
use crate::chars::dprof::store::parse_principal;
use crate::chars::dprof::{Branch, DprofState};
use crate::rules::{accepted_by_schema, definition, Shape, ACCEPTED_BY, ADOPT_COMMAND};
use fid_canon::CValue;
use fid_io_reg::Principal;
use fid_registry::{CommandDef, DefError};
use std::collections::BTreeMap;

/// The parameter with which a call accepts the rules too, if the project has none.
pub const ACCEPT_RULES: &str = "accept_rules";
/// The event types of the two commands besides their own: the rules, if they were accepted with them.
const ALSO: &[&str] = &[ADOPT_COMMAND];

/// Command ID and event type.
pub const SET_PLAN_COMMAND: &str = "gdt.set_plan_spec@1";

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn obj<const N: usize>(items: [(&str, CValue); N]) -> CValue {
    CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn strs(items: &[&str]) -> CValue {
    CValue::Arr(items.iter().map(|s| text(s)).collect())
}

/// Runs the command and gives its event; the caller journals it unless this is a dry run, for which
/// it passes a copy of the state. `req.char` is the plan.
pub fn set_plan_spec(
    specs: &mut SpecState,
    dprof: &DprofState,
    principal: Principal,
    req: &SetRequest<'_>,
) -> Result<CValue, SpecError> {
    let new = requested(req)?;
    let old = PlanId::parse(req.char).and_then(|p| specs.plan_default(&p).cloned());
    specs.set_plan_default(dprof, req.char, Some(new.clone()))?;
    Ok(obj([
        ("branch", text(Branch::Working.as_str())),
        ("command", text(SET_PLAN_COMMAND)),
        ("new", new.to_cvalue()),
        ("old", opt_cvalue(old.as_ref())),
        ("plan", text(req.char)),
        ("principal", text(principal.as_str())),
    ]))
}

/// Runs a recorded event again. It fails unless the state gives the same event.
pub fn apply_plan_event(specs: &mut SpecState, dprof: &DprofState, event: &CValue) -> Result<(), SpecError> {
    let bad = |reason| SpecError::Event { reason };
    let CValue::Obj(o) = event else { return Err(bad("wrong_type")) };
    let get = |o: &BTreeMap<String, CValue>, k: &str| match o.get(k) {
        Some(CValue::Str(s)) => Ok(s.clone()),
        _ => Err(bad("wrong_type")),
    };
    let principal = parse_principal(&get(o, "principal")?).ok_or_else(|| bad("bad_principal"))?;
    let plan = get(o, "plan")?;
    let new = GoverningSpec::from_cvalue(o.get("new").ok_or_else(|| bad("bad_keys"))?, bad)?;
    let standards: Vec<String> = new.standards().iter().map(ToString::to_string).collect();
    let standards: Vec<&str> = standards.iter().map(String::as_str).collect();
    let profile = new.defaults_profile().to_string();
    let req = SetRequest {
        char: &plan,
        dialect: dialect_wire(new.dialect()),
        standards: &standards,
        defaults_profile: &profile,
    };
    if set_plan_spec(specs, dprof, principal, &req)? != *event {
        return Err(bad("divergent"));
    }
    Ok(())
}

/// `gdt.set_governing_spec@1` and [`SET_PLAN_COMMAND`], both W2.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let id = |d: &str| {
        obj([
            ("description", text(d)),
            ("pattern", text("^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$")),
            ("type", text("string")),
        ])
    };
    let params = |what: &'static str, doc: &str| {
        obj([
            ("additionalProperties", CValue::Bool(false)),
            (
                "properties",
                obj([
                    (
                        ACCEPT_RULES,
                        obj([
                            ("description", text("Also accepts the draft evaluation rules of this program for the project, as gdt.adopt_rules does, if it has none yet.")),
                            ("type", text("boolean")),
                        ]),
                    ),
                    (
                        "defaults_profile",
                        obj([
                            (
                                "description",
                                text("The defaults profile, as gdt.show_rules prints it; the digest can be left out. Without it, the one of the rules of the project."),
                            ),
                            ("maxLength", CValue::Num(256.0)),
                            ("type", text("string")),
                        ]),
                    ),
                    ("dialect", obj([("description", text("ASME if it is left out. The rules of this version have no profile for ISO.")), ("enum", strs(&["ASME", "ISO"])), ("type", text("string"))])),
                    (
                        "standards",
                        obj([
                            (
                                "description",
                                text("The standards with their editions, for example std:asme:y14.5:2018, which is used if it is left out."),
                            ),
                            ("items", obj([("maxLength", CValue::Num(128.0)), ("type", text("string"))])),
                            ("maxItems", CValue::Num(MAX_STANDARDS as f64)),
                            ("minItems", CValue::Num(1.0)),
                            ("type", text("array")),
                        ]),
                    ),
                    (what, id(doc)),
                ]),
            ),
            ("required", strs(&[what])),
            ("type", text("object")),
        ])
    };
    let result = |what: &'static str| {
        obj([
            ("additionalProperties", CValue::Bool(false)),
            (
                "properties",
                obj([
                    ("branch", obj([("enum", strs(&["agent", "working"])), ("type", text("string"))])),
                    ("dry_run", obj([("type", text("boolean"))])),
                    ("governing_spec", obj([("type", text("object"))])),
                    (ACCEPTED_BY, accepted_by_schema(false)),
                    (what, obj([("type", text("string"))])),
                ]),
            ),
            ("required", strs(&["branch", "dry_run", "governing_spec", ACCEPTED_BY, what])),
            ("type", text("object")),
        ])
    };
    Ok(vec![
        definition(Shape {
            id: SET_COMMAND,
            title: "Set the governing spec",
            description: "Sets the standard, edition and defaults profile that a characteristic is evaluated with.",
            params: params("char", "The characteristic."),
            result: result("char"),
            class: "W2",
            also: ALSO,
        })?,
        definition(Shape {
            id: SET_PLAN_COMMAND,
            title: "Set the governing spec of a plan",
            description: "Sets the standard, edition and defaults profile that new characteristics of a plan take over and that its datum labels follow. Existing characteristics keep theirs.",
            params: params("plan", "The plan."),
            result: result("plan"),
            class: "W2",
            also: ALSO,
        })?,
    ])
}
