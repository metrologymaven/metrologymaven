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
        CValue::Num(_) => true,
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

/// The names in the expression `source`, without what stands in its texts.
fn names(source: &str) -> BTreeSet<&str> {
    let mut out = BTreeSet::new();
    let mut rest = source;
    while !rest.is_empty() {
        let (code, text) = rest.split_once('"').unwrap_or((rest, ""));
        out.extend(code.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|name| !name.is_empty()));
        let mut skip = false;
        let end = text.char_indices().find(|(_, c)| {
            let ends = *c == '"' && !skip;
            skip = *c == '\\' && !skip;
            ends
        });
        rest = end.and_then(|(at, _)| text.get(at.saturating_add(1)..)).unwrap_or_default();
    }
    out
}

/// The expression without brackets around the whole of it.
fn bare_of(source: &str) -> &str {
    let mut source = source.trim();
    while let Some(inner) = source.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        source = inner.trim();
    }
    source
}

/// The arguments of a row, each with its expression or its literal.
fn args(row: &CValue) -> impl Iterator<Item = (&str, Option<&str>, Option<&CValue>)> {
    let all = if let Some(CValue::Arr(all)) = member(row, "args") { all.as_slice() } else { &[] };
    all.iter().filter_map(|a| Some((text(member(a, "name"))?, text(member(a, "expr")), member(a, "literal"))))
}

/// Where a step is: in the main part, or in a subroutine, whose parameters are its own.
type Scope<'r> = &'r str;
/// A name as a scope knows it. What a subroutine returns has an empty name.
type Node<'r> = (Scope<'r>, &'r str);
const MAIN: &str = "";

/// Where the values of a program go.
struct Ways<'r> {
    rows: Vec<(Scope<'r>, &'r CValue)>,
    /// The names that belong to a subroutine: its parameters, and what it binds.
    own: BTreeSet<Node<'r>>,
    /// To what other names a name gives its value.
    to: BTreeMap<Node<'r>, Vec<Node<'r>>>,
}

impl<'r> Ways<'r> {
    fn of(rows: &'r [CValue]) -> Ways<'r> {
        let mut scope = MAIN;
        let mut out = Ways { rows: Vec::new(), own: BTreeSet::new(), to: BTreeMap::new() };
        for row in rows {
            // `main:0`, `sub/<name>:0`; the steps inside of another one follow it and have its scope.
            let at = text(member(row, "at")).and_then(|at| at.rsplit_once(':')).map_or(MAIN, |(block, _)| block);
            if at == "main" {
                scope = MAIN;
            } else if let Some(name) = at.strip_prefix("sub/") {
                scope = name;
            }
            out.rows.push((scope, row));
        }
        let called = |row: &'r CValue| args(row).find(|(n, ..)| *n == "subroutine").and_then(|(_, _, v)| text(v));
        // A subroutine that nobody calls never runs, and nothing says what its parameters are.
        let used: BTreeSet<&str> = out.rows.iter().filter_map(|(_, row)| called(row)).collect();
        out.rows.retain(|(scope, _)| *scope == MAIN || used.contains(scope));
        for (scope, row) in &out.rows {
            if let Some(callee) = called(row) {
                out.own.extend(args(row).filter_map(|(n, ..)| Some((callee, n.strip_prefix("args.")?))));
            }
            if let Some(bind) = text(member(row, "bind")).filter(|_| *scope != MAIN) {
                out.own.insert((scope, bind));
            }
        }
        let mut to: BTreeMap<Node<'r>, Vec<Node<'r>>> = BTreeMap::new();
        for (scope, row) in &out.rows {
            if text(member(row, "command")).is_some() {
                continue;
            }
            let callee = called(row);
            let var = args(row).find(|(n, ..)| *n == "var").and_then(|(_, _, v)| text(v));
            for (arg, source, _) in args(row) {
                let goes = match (callee, arg.strip_prefix("args.")) {
                    (Some(callee), Some(param)) => Some((callee, param)),
                    _ if text(member(row, "kind")) == Some("return") => Some((*scope, "")),
                    _ => var.map(|var| out.node(scope, var)),
                };
                for name in source.map(names).unwrap_or_default() {
                    to.entry(out.node(scope, name)).or_default().extend(goes);
                }
            }
            if let (Some(callee), Some(bind)) = (callee, text(member(row, "bind"))) {
                to.entry((callee, "")).or_default().push(out.node(scope, bind));
            }
        }
        out.to = to;
        out
    }

    /// What `name` means in `scope`: its own, or one of the program.
    fn node(&self, scope: Scope<'r>, name: &'r str) -> Node<'r> {
        if self.own.contains(&(scope, name)) {
            (scope, name)
        } else {
            (MAIN, name)
        }
    }

    /// The names that get the value of the parameter `name` of the program.
    fn from(&self, name: &'r str) -> BTreeSet<Node<'r>> {
        let mut all = BTreeSet::new();
        let mut open = vec![(MAIN, name)];
        while let Some(node) = open.pop() {
            if all.insert(node) {
                open.extend(self.to.get(&node).into_iter().flatten());
            }
        }
        all
    }
}

/// Checks the typed bindings of a run by what the steps `rows` of its program do with them, and puts the quantities
/// in them as the bus takes them. `unseen` says that the run may be of another version than the one with these steps.
pub fn check(
    cmd: &str,
    typed: &BTreeSet<String>,
    rows: &[CValue],
    unseen: bool,
    schemas: &BTreeMap<String, CValue>,
    params: &mut CValue,
) -> Result<(), String> {
    let ways = Ways::of(rows);
    for binding in typed_ones(cmd, typed, params) {
        for (name, value) in binding.iter_mut().filter(|(_, v)| may_measure(v)) {
            if unseen && matches!(value, CValue::Str(_)) && written::bare(value) {
                return Err(format!(
                    "`{0}`: another version of the program will run than the one that fid sees, an open draft or a \
                     newer version, so it cannot tell what a number without a unit is there. Give the unit, or the parameters in a file, as --params -",
                    escaped(name, 60)
                ));
            }
            if let Some(new) = one(name, value, &ways, schemas)
                .map_err(|why| format!("the parameter `{}` of the program, {why}", escaped(name, 60)))?
            {
                *value = new;
            }
        }
    }
    Ok(())
}

/// The value as the steps take it; none where it is right as it is.
fn one<'r>(
    name: &'r str,
    value: &CValue,
    ways: &Ways<'r>,
    schemas: &BTreeMap<String, CValue>,
) -> Result<Option<CValue>, String> {
    let known = ways.from(name);
    // A zero needs no unit, but the program takes a quantity as one.
    let zero = matches!(value, CValue::Num(x) if *x == 0.0);
    let typed = if zero { CValue::Str("0".to_string()) } else { value.clone() };
    let mut forms: Vec<CValue> = Vec::new();
    for (scope, row) in &ways.rows {
        let Some(cmd) = text(member(row, "command")) else { continue };
        for (arg, source, _) in args(row) {
            let Some(source) = source else { continue };
            if known.contains(&ways.node(scope, bare_of(source))) {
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
                let given = BTreeMap::from([("literal".to_string(), typed.clone())]);
                step.insert(arg.to_string(), CValue::Obj(given));
                written::step_of(cmd, &mut step, schemas)?;
                if let Some(new) = step.get(arg).and_then(|given| member(given, "literal")) {
                    if !forms.contains(new) {
                        forms.push(new.clone());
                    }
                }
            } else if names(source).iter().any(|n| known.contains(&ways.node(scope, n)))
                && written::is_written(cmd, arg)
                && written::bare(value)
            {
                return Err(format!("in the step of {cmd}: `{arg}` is made from it, and it has no unit"));
            }
        }
    }
    Ok(match forms.as_slice() {
        [new] if zero => Some(new.clone()).filter(|new| matches!(new, CValue::Obj(_))),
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
            r#"[{{"at":"main:0","command":null,"args":[{{"name":"subroutine","literal":"s"}},{{"name":"args.a","expr":"p"}}]}},{}]"#,
            NOISE.replace("E", "a").replacen('{', r#"{"at":"sub/s:0","#, 1)
        );
        // Out of a subroutine again.
        let back = format!(
            r#"[{{"at":"main:0","bind":"v","command":null,"args":[{{"name":"subroutine","literal":"s"}},{{"name":"args.a","expr":"(p)"}}]}},
                {},{{"at":"sub/s:0","command":null,"kind":"return","args":[{{"name":"expr","expr":"a"}}]}}]"#,
            NOISE.replace("E", "v").replacen('{', r#"{"at":"main:1","#, 1)
        );
        for rows in [&as_it_is, &assigned, &called, &back] {
            for cmd in [RUN, BATCH] {
                assert!(sent(cmd, false, r#""2""#, rows).unwrap_err().contains("2mm2 or 2m2"), "{rows}");
                assert_eq!(sent(cmd, false, r#""2mm2""#, rows).unwrap(), r#""2mm2""#, "{rows}");
            }
        }
        // Made into something else on the way.
        let made = format!("[{}]", NOISE.replace('E', "p + v"));
        assert!(sent(RUN, false, r#""2""#, &made).unwrap_err().contains("no unit"));
        // The subroutine has a `p` of its own, which gets something else; and a name in a text is none.
        let own = format!(
            r#"[{{"at":"main:0","command":null,"args":[{{"name":"subroutine","literal":"s"}},{{"name":"args.p","literal":"2mm2"}}]}},{}]"#,
            NOISE.replace("E", "p").replacen('{', r#"{"at":"sub/s:0","#, 1)
        );
        assert_eq!(sent(RUN, false, r#""2""#, &own).unwrap(), r#""2""#);
        let idle = format!("[{}]", NOISE.replace("E", "p").replacen('{', r#"{"at":"sub/s:0","#, 1));
        assert_eq!(sent(RUN, false, r#""2""#, &idle).unwrap(), r#""2""#);
        let text = format!("[{}]", NOISE.replace("E", r#"v + \"p\""#));
        assert_eq!(sent(RUN, false, r#""2""#, &text).unwrap(), r#""2""#);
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
        assert!(sent(RUN, false, "0", x).unwrap().contains(r#""value":"0""#));
        assert_eq!(sent(RUN, false, "0", "[]").unwrap(), "0");
    }

    /// Many variables that get their value from each other, the last one first.
    #[test]
    fn a_long_chain_takes_no_time() {
        let assign = |i: usize| {
            let from = if i == 0 { "p".to_string() } else { format!("v{}", i - 1) };
            format!(
                r#"{{"command":null,"args":[{{"name":"var","literal":"v{i}"}},{{"name":"expr","expr":"{from}"}}]}}"#
            )
        };
        let all: Vec<String> = (0..5000).rev().map(assign).collect();
        let rows = format!("[{},{}]", all.join(","), NOISE.replace('E', "v4999"));
        let start = std::time::Instant::now();
        assert!(sent(RUN, false, r#""2""#, &rows).is_err());
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }

    /// The steps are those of an open draft, and an older version runs.
    #[test]
    fn what_is_not_seen_is_not_guessed() {
        assert!(sent(RUN, true, r#""2""#, "[]").unwrap_err().contains("another version"));
        assert_eq!(sent(RUN, true, r#""SN-2""#, "[]").unwrap(), r#""SN-2""#);
    }
}
