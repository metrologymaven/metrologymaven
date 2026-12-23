//! The parameters of a program, typed for a run (REQ-AUTO.CLI.ARGS-014). A program says that a parameter is a text
//! or a number, and not always that it is an area: `mesh.remove_noise@1` takes one as a text. What a value means is
//! what the steps do with it. So the program is asked first, as for a change to a step ([`crate::patches`]), and a
//! value that is an argument of a step as it stands follows the rules for the flags of that command.

use std::collections::{BTreeMap, BTreeSet};

use fid_canon::CValue;

use crate::args::escaped;
use crate::patches::{member, text};
use crate::written;

/// The commands that run a program.
const RUN: &str = "program.run@1";
const BATCH: &str = "program.run_batch@1";

/// The bindings that were typed: one, or one for each run.
fn typed_ones<'p>(
    cmd: &str,
    typed: &BTreeSet<String>,
    params: &'p mut CValue,
) -> Vec<&'p mut BTreeMap<String, CValue>> {
    let CValue::Obj(params) = params else { return Vec::new() };
    let of = |v: Option<&'p mut CValue>| if let Some(CValue::Obj(o)) = v { Some(o) } else { None };
    match cmd {
        RUN if typed.contains("binding") => of(params.get_mut("binding")).into_iter().collect(),
        BATCH if typed.contains("bindings") => match params.get_mut("bindings") {
            Some(CValue::Arr(all)) => {
                all.iter_mut().filter_map(|one| of(Some(one)).and_then(|o| of(o.get_mut("binding")))).collect()
            }
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// Whether something in `v` can be a quantity.
fn may_measure(v: &CValue) -> bool {
    match v {
        CValue::Num(x) => *x != 0.0,
        CValue::Str(s) => s.bytes().any(|b| b.is_ascii_digit()),
        CValue::Arr(all) => all.iter().any(may_measure),
        CValue::Obj(o) => !o.contains_key("unit") && o.values().any(may_measure),
        _ => false,
    }
}

/// The program whose steps have to be known, if a typed value can be a quantity.
pub(crate) fn asks(cmd: &str, typed: &BTreeSet<String>, params: &CValue) -> Option<String> {
    if ![RUN, BATCH].contains(&cmd) {
        return None;
    }
    let mut own = params.clone();
    let any = typed_ones(cmd, typed, &mut own).iter().any(|b| b.values().any(may_measure));
    any.then(|| text(member(params, "program")).map(str::to_string)).flatten()
}

/// The names in the expression `source`.
fn names(source: &str) -> BTreeSet<&str> {
    source.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|name| !name.is_empty()).collect()
}

/// The arguments of a row, each with its expression or its literal.
fn args(row: &CValue) -> impl Iterator<Item = (&str, Option<&str>, Option<&CValue>)> {
    let all = if let Some(CValue::Arr(all)) = member(row, "args") { all.as_slice() } else { &[] };
    all.iter().filter_map(|a| Some((text(member(a, "name"))?, text(member(a, "expr")), member(a, "literal"))))
}

/// The names under which the steps know the parameter `name`: its own, and those of the variables and of the
/// parameters of subroutines that it is given to.
fn known_as(name: &str, rows: &[CValue]) -> BTreeSet<String> {
    let mut all = BTreeSet::from([name.to_string()]);
    loop {
        let before = all.len();
        for row in rows.iter().filter(|row| text(member(row, "command")).is_none()) {
            let var = args(row).find(|(n, ..)| *n == "var").and_then(|(_, _, v)| text(v));
            for (arg, source, _) in args(row) {
                if source.is_some_and(|s| names(s).iter().any(|n| all.contains(*n))) {
                    all.extend(arg.strip_prefix("args.").or(var).map(str::to_string));
                }
            }
        }
        if all.len() == before {
            return all;
        }
    }
}

/// Checks the typed bindings of a run by what the steps `rows` of its program do with them, and puts the quantities
/// in them as the bus takes them. `unseen` says that the run may be of another version than the one with these steps.
pub(crate) fn check(
    cmd: &str,
    typed: &BTreeSet<String>,
    rows: &[CValue],
    unseen: bool,
    schemas: &BTreeMap<String, CValue>,
    params: &mut CValue,
) -> Result<(), String> {
    for binding in typed_ones(cmd, typed, params) {
        for (name, value) in binding.iter_mut().filter(|(_, v)| may_measure(v)) {
            if unseen && matches!(value, CValue::Str(_)) && written::bare(value) {
                return Err(format!(
                    "`{0}`: the program has an open draft, so fid cannot see what the version that runs does with a \
                     number without a unit. Give the unit, or the parameters in a file, as --params -",
                    escaped(name, 60)
                ));
            }
            if let Some(new) = one(name, value, rows, schemas)
                .map_err(|why| format!("the parameter `{}` of the program, {why}", escaped(name, 60)))?
            {
                *value = new;
            }
        }
    }
    Ok(())
}

/// The value as the steps take it; none where it is right as it is.
fn one(
    name: &str,
    value: &CValue,
    rows: &[CValue],
    schemas: &BTreeMap<String, CValue>,
) -> Result<Option<CValue>, String> {
    let known = known_as(name, rows);
    let mut forms: Vec<CValue> = Vec::new();
    for row in rows {
        let Some(cmd) = text(member(row, "command")) else { continue };
        for (arg, source, _) in args(row) {
            let Some(source) = source else { continue };
            if known.contains(source.trim()) {
                // The step as it will be, of which only a unit beside the value and the kind of a relation matter.
                let mut step = BTreeMap::new();
                for (other, _, literal) in args(row) {
                    let says = ["unit", "length_unit", "variant"].contains(&other);
                    let given = match literal.filter(|_| says) {
                        Some(v) => BTreeMap::from([("literal".to_string(), v.clone())]),
                        None => BTreeMap::from([("expr".to_string(), CValue::Str(other.to_string()))]),
                    };
                    step.insert(other.to_string(), CValue::Obj(given));
                }
                let given = BTreeMap::from([("literal".to_string(), value.clone())]);
                step.insert(arg.to_string(), CValue::Obj(given));
                written::step_of(cmd, &mut step, schemas)?;
                if let Some(new) = step.get(arg).and_then(|given| member(given, "literal")) {
                    if !forms.contains(new) {
                        forms.push(new.clone());
                    }
                }
            } else if names(source).iter().any(|n| known.contains(*n))
                && written::is_written(cmd, arg)
                && written::bare(value)
            {
                return Err(format!("in the step of {cmd}: `{arg}` is made from it, and it has no unit"));
            }
        }
    }
    Ok(match forms.as_slice() {
        [new] if new != value => Some(new.clone()),
        _ => None,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn json(s: &str) -> CValue {
        fid_canon::parse(s.as_bytes()).unwrap()
    }

    /// What is sent of a typed value of the parameter `p`, in a program with these steps.
    fn sent(cmd: &str, unseen: bool, value: &str, rows: &str) -> Result<String, String> {
        let schemas = BTreeMap::from([
            ("mesh.remove_noise@1".to_string(), json(r#"{"properties":{"min_area":{"type":"string"}}}"#)),
            (
                "construct.build_point@1".to_string(),
                json(r#"{"properties":{"x":{"type":"number","x-quantity":"length","x-unit":"m"}}}"#),
            ),
        ]);
        let CValue::Arr(rows) = json(rows) else { panic!() };
        let (text, typed) = match cmd {
            BATCH => (format!(r#"{{"program":"P","bindings":[{{"binding":{{"p":{value}}}}}]}}"#), "bindings"),
            _ => (format!(r#"{{"program":"P","binding":{{"p":{value}}}}}"#), "binding"),
        };
        let mut params = json(&text);
        check(cmd, &BTreeSet::from([typed.to_string()]), &rows, unseen, &schemas, &mut params)?;
        let mut own = params.clone();
        let one = typed_ones(cmd, &BTreeSet::from([typed.to_string()]), &mut own).remove(0).remove("p").unwrap();
        Ok(String::from_utf8(fid_canon::to_canonical_bytes(&one).unwrap()).unwrap())
    }

    const NOISE: &str =
        r#"{"command":"mesh.remove_noise@1","args":[{"name":"min_area","expr":"E"},{"name":"mesh","literal":"5"}]}"#;

    #[test]
    fn a_value_goes_where_its_name_goes() {
        let as_it_is = format!("[{}]", NOISE.replace('E', " p "));
        let assigned = format!(
            r#"[{{"command":null,"args":[{{"name":"var","literal":"v"}},{{"name":"expr","expr":"p"}}]}},{}]"#,
            NOISE.replace('E', "v")
        );
        let called = format!(
            r#"[{{"command":null,"args":[{{"name":"subroutine","literal":"s"}},{{"name":"args.a","expr":"p"}}]}},{}]"#,
            NOISE.replace('E', "a")
        );
        for rows in [&as_it_is, &assigned, &called] {
            for cmd in [RUN, BATCH] {
                assert!(sent(cmd, false, r#""2""#, rows).unwrap_err().contains("2mm2 or 2m2"), "{rows}");
                assert_eq!(sent(cmd, false, r#""2mm2""#, rows).unwrap(), r#""2e-6""#, "{rows}");
            }
        }
        // Made into something else on the way.
        let made = format!("[{}]", NOISE.replace('E', "p + v"));
        assert!(sent(RUN, false, r#""2""#, &made).unwrap_err().contains("no unit"));
        // A name that only looks alike, and a parameter that means no quantity.
        let other = format!("[{}]", NOISE.replace('E', "pp"));
        assert_eq!(sent(RUN, false, r#""2""#, &other).unwrap(), r#""2""#);
        assert_eq!(sent(RUN, false, "2", "[]").unwrap(), "2");
    }

    #[test]
    fn a_length_gets_there_as_a_quantity() {
        let x = r#"[{"command":"construct.build_point@1","args":[{"name":"x","expr":"p"}]}]"#;
        assert_eq!(sent(RUN, false, r#""5mm""#, x).unwrap(), r#"{"unit":"mm","value":"5"}"#);
        assert_eq!(sent(RUN, false, r#"{"unit":"mm","value":"5"}"#, x).unwrap(), r#"{"unit":"mm","value":"5"}"#);
        assert!(sent(RUN, false, "5", x).unwrap_err().contains("5mm"));
    }

    /// The steps are those of an open draft, and an older version runs.
    #[test]
    fn what_is_not_seen_is_not_guessed() {
        assert!(sent(RUN, true, r#""2""#, "[]").unwrap_err().contains("open draft"));
        assert_eq!(sent(RUN, true, r#""SN-2""#, "[]").unwrap(), r#""SN-2""#);
    }
}
