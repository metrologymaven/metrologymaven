//! Turning a recorded literal into a program parameter (spec node `AUTO.REC.LIFT.VALUES`).
//!
//! The parameter has the type the command's schema gives the argument, and the recorded literal as
//! its default, so a run with the defaults sends what was recorded. Not every literal can be one:
//!
//! - a value of record (a nominal, a limit) is never computed from an expression (C1), so it stays
//!   a literal;
//! - a quantity must have been written as `{unit, value}`. A bare number in the schema's unit would
//!   go out in another form than it was recorded in;
//! - an element the program makes itself is a new one in every run, so nobody can name it before;
//!   only a shared one can be a parameter;
//! - a list, an object or a choice has no parameter type.

use crate::draft::text_of;
use crate::lift::{each_step, names, LiftReplay, SameArguments};
use fid_canon::{to_canonical_bytes, CValue};
use fid_program::expr::types::value_of_record;
use fid_program::family::ParamType;
use fid_program::interp::links::{identities, Elements};
use fid_program::{Arg, Opaque, Program, StepKind, Uuid7};
use fid_registry::{CommandDef, CommandRef, FsEffect, Manifest};
use std::collections::BTreeMap;
use std::fmt;

/// What to lift.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub step: Uuid7,
    pub arg: String,
    /// The new parameter.
    pub name: String,
    pub description: Option<String>,
    /// Also every other literal of the same type and the same canonical value.
    pub all_equal: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValueError {
    UnknownStep(Uuid7),
    /// The step has no such argument, or it is an expression already.
    NotALiteral,
    /// No parameter can hold it (module docs); says why.
    NotLiftable(&'static str),
    NameConflict(String),
    /// The step whose arguments would differ.
    NotIdentical(Uuid7),
}

impl ValueError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            ValueError::UnknownStep(_) => "unknown_step",
            ValueError::NotALiteral => "not_a_literal",
            ValueError::NotLiftable(_) => "not_liftable",
            ValueError::NameConflict(_) => "name_conflict",
            ValueError::NotIdentical(_) => "lift_not_identical",
        }
    }
}

impl fmt::Display for ValueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        match self {
            ValueError::UnknownStep(s) | ValueError::NotIdentical(s) => write!(f, "{code}: {s}"),
            ValueError::NotALiteral => f.write_str(code),
            ValueError::NotLiftable(why) => write!(f, "{code}: {why}"),
            ValueError::NameConflict(n) => write!(f, "{code}: {n}"),
        }
    }
}

impl std::error::Error for ValueError {}

/// The parameter type of an argument: the wire name and, for a quantity, its kind.
type ArgType = (String, Option<String>);

fn text<'a>(o: &'a Opaque, k: &str) -> Option<&'a str> {
    match o.get(k) {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}

/// The parameter type `arg` of `def` has, by its schema.
fn arg_type(def: &CommandDef, arg: &str) -> Result<ArgType, &'static str> {
    const NONE: &str = "a parameter cannot have the argument's type";
    let CValue::Obj(schema) = &def.params_schema else { return Err(NONE) };
    let Some(CValue::Obj(props)) = schema.get("properties") else { return Err(NONE) };
    let Some(prop) = props.get(arg) else { return Err("the command has no such argument") };
    if value_of_record(prop, &def.params_schema, 0) {
        return Err("a value of record is never computed, so it stays a literal");
    }
    let CValue::Obj(p) = prop else { return Err(NONE) };
    if let Some(kind) = text(p, "x-quantity") {
        return Ok((ParamType::Quantity.name(), Some(kind.to_owned())));
    }
    if let Some(entity) = text(p, "x-ref") {
        let name = format!("ref:{entity}");
        return ParamType::parse(&name).map(|t| (t.name(), None)).ok_or(NONE);
    }
    if p.get("path_like") == Some(&CValue::Bool(true)) {
        let reads = def.fs_effect == FsEffect::ReadRoot;
        return if reads {
            Ok((ParamType::DataHandle.name(), None))
        } else {
            Err("the argument names a file to write")
        };
    }
    if p.contains_key("enum") {
        return Err(NONE);
    }
    match text(p, "type") {
        Some(t @ ("boolean" | "integer" | "number" | "string")) => Ok((t.to_owned(), None)),
        _ => Err(NONE),
    }
}

/// Whether `v` is written as a value of a parameter of type `ty`.
fn fits(ty: &ArgType, v: &CValue) -> bool {
    match (ty.0.as_str(), v) {
        ("quantity", CValue::Obj(o)) => o.len() == 2 && text(o, "unit").is_some() && text(o, "value").is_some(),
        ("boolean", CValue::Bool(_)) | ("integer" | "number", CValue::Num(_)) => true,
        ("quantity" | "boolean" | "integer" | "number", _) => false,
        (_, v) => matches!(v, CValue::Str(_)),
    }
}

/// The program with the literal lifted, and the steps it rewrote, in document order.
pub fn lift_value(
    program: &Program,
    manifest: &Manifest,
    choice: &Choice,
) -> Result<(Program, Vec<Uuid7>), ValueError> {
    if names(program).contains(&choice.name) {
        return Err(ValueError::NameConflict(choice.name.clone()));
    }
    // Every literal argument, in document order.
    let mut literals: Vec<(Uuid7, &String, &CValue, Option<&CommandDef>)> = Vec::new();
    each_step(program, &mut |s| {
        if let StepKind::Invoke { command, major, args, .. } = &s.kind {
            let def = manifest.commands.get(&CommandRef { id: command.clone(), major: *major });
            let literal = args.iter().filter_map(|(n, a)| if let Arg::Literal(v) = a { Some((n, v)) } else { None });
            literals.extend(literal.map(|(n, v)| (s.step_id, n, v, def)));
        }
    });
    if !program.step_ids().contains(&choice.step) {
        return Err(ValueError::UnknownStep(choice.step));
    }
    let chosen = literals.iter().find(|(s, n, ..)| *s == choice.step && **n == choice.arg);
    let (_, _, value, def) = chosen.ok_or(ValueError::NotALiteral)?;
    let def = def.ok_or(ValueError::NotLiftable("the manifest has no such command"))?;
    let ty = arg_type(def, &choice.arg).map_err(ValueError::NotLiftable)?;
    if !fits(&ty, value) {
        return Err(ValueError::NotLiftable("the literal is not written as a value of the argument's type"));
    }
    let mut own = std::collections::BTreeSet::new();
    identities(value, &mut own);
    let Elements { shared, files, .. } = Elements::read(&program.meta).map_err(ValueError::NotLiftable)?;
    if text_of(value).is_some_and(|v| files.contains_key(v)) {
        return Err(ValueError::NotLiftable("another step of the program writes this file"));
    }
    if ty.0 != ParamType::DataHandle.name() && !own.is_subset(&shared) {
        return Err(ValueError::NotLiftable("the program makes this element itself, so no caller can give it"));
    }
    let bytes = |v: &CValue| to_canonical_bytes(v).ok();
    let equal = |(_, n, v, d): &(Uuid7, &String, &CValue, Option<&CommandDef>)| {
        let same_type = d.is_some_and(|d| arg_type(d, n).as_ref() == Ok(&ty));
        choice.all_equal && same_type && bytes(v).is_some() && bytes(v) == bytes(value)
    };
    let picked: BTreeMap<(Uuid7, String), ()> = literals
        .iter()
        .filter(|l| (l.0 == choice.step && *l.1 == choice.arg) || equal(l))
        .map(|l| ((l.0, l.1.clone()), ()))
        .collect();

    let mut param = Opaque::from([
        ("default".to_owned(), (*value).clone()),
        ("name".to_owned(), CValue::Str(choice.name.clone())),
        ("required".to_owned(), CValue::Bool(true)),
        ("type".to_owned(), CValue::Str(ty.0.clone())),
    ]);
    if let Some(kind) = &ty.1 {
        param.insert("quantity_kind".to_owned(), CValue::Str(kind.clone()));
    }
    if let Some(d) = &choice.description {
        param.insert("description".to_owned(), CValue::Str(d.clone()));
    }
    let mut out = program.clone();
    out.params.push(param);
    crate::lift::each_step_mut(&mut out, &mut |s| {
        let id = s.step_id;
        if let StepKind::Invoke { args, .. } = &mut s.kind {
            for (name, arg) in args {
                if picked.contains_key(&(id, name.clone())) {
                    *arg = Arg::Expr(choice.name.clone());
                }
            }
        }
    });
    if let Some(step) = SameArguments.first_divergent(program, &out) {
        return Err(ValueError::NotIdentical(step));
    }
    let rewritten = program.step_ids().into_iter().filter(|s| picked.keys().any(|(p, _)| p == s)).collect();
    Ok((out, rewritten))
}
