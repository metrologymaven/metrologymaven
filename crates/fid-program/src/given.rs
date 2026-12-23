//! Which inputs of a run reach which argument of a step (decision D-125, 14).
//!
//! A run gets values from whoever starts it, through the parameters of the program, and from whoever answers its
//! questions. Every other value was written into the program when it was made. Two equal values do not tell which
//! of the two they are, so it is read from the program: an expression that uses a parameter, or a variable that got
//! its value from one, brings the input along. The result of a step does not: an element made from others is
//! followed to those ([`crate::interp::links`]). Neither does a condition: it chooses, and gives no value.

use crate::fmt::{Arg, LoopMode, Program, Step, StepKind, Uuid7};
use fid_canon::CValue;
use std::collections::{BTreeMap, BTreeSet};

/// The inputs behind a value: the name of a parameter, or `answer:<step_id>` for what an operator entered.
pub type Inputs = BTreeSet<String>;

/// The names that `expr` reads: no text in quotes, and no member of a result.
fn names(expr: &str) -> BTreeSet<&str> {
    let mut out = BTreeSet::new();
    let (mut start, mut quote, mut member) = (None, None, false);
    let mut before = ' ';
    for (i, c) in expr.char_indices().chain([(expr.len(), ' ')]) {
        if let Some(q) = quote {
            if c == q && before != '\\' {
                quote = None;
            }
            // `\\` ends an escape and begins none.
            before = if before == '\\' && c == '\\' { ' ' } else { c };
            continue;
        }
        let word = c.is_alphanumeric() || c == '_';
        if word && start.is_none() {
            (start, member) = (Some(i), before == '.');
        } else if !word {
            if let Some(name) = start.take().and_then(|s| expr.get(s..i)).filter(|_| !member) {
                out.insert(name);
            }
            if c == '"' || c == '\'' {
                quote = Some(c);
            }
        }
        before = c;
    }
    out
}

/// What is known so far: the inputs behind each name, inside each subroutine (`""` is the main program).
#[derive(Default, PartialEq, Clone)]
struct Known {
    values: BTreeMap<(String, String), Inputs>,
    /// What each subroutine returns.
    returned: BTreeMap<String, Inputs>,
}

impl Known {
    fn of(&self, scope: &str, expr: &str) -> Inputs {
        let one = |name: &str| {
            let own = self.values.get(&(scope.to_owned(), name.to_owned()));
            own.or_else(|| self.values.get(&(String::new(), name.to_owned()))).cloned().unwrap_or_default()
        };
        names(expr).into_iter().flat_map(one).collect()
    }

    /// `name` got a value with `inputs`. A variable of the program can be written in a subroutine.
    fn add(&mut self, scope: &str, name: &str, inputs: Inputs) {
        let global = (String::new(), name.to_owned());
        let own = (scope.to_owned(), name.to_owned());
        let at = if !self.values.contains_key(&own) && self.values.contains_key(&global) { global } else { own };
        self.values.entry(at).or_default().extend(inputs);
    }

    fn arg(&self, scope: &str, arg: &Arg) -> Inputs {
        match arg {
            Arg::Expr(e) => self.of(scope, e),
            Arg::Literal(_) => Inputs::new(),
        }
    }

    fn steps(&mut self, scope: &str, steps: &[Step]) {
        for step in steps {
            match &step.kind {
                StepKind::Assign { var, expr } => {
                    let of = self.of(scope, expr);
                    self.add(scope, var, of);
                }
                StepKind::Operator { descriptor } => {
                    let Some(CValue::Arr(fields)) = descriptor.get("fields") else { continue };
                    for field in fields {
                        if let CValue::Obj(f) = field {
                            if let Some(CValue::Str(name)) = f.get("name") {
                                self.add(scope, name, Inputs::from([format!("answer:{}", step.step_id)]));
                            }
                        }
                    }
                }
                StepKind::If { branches, else_body } => {
                    branches.iter().for_each(|b| self.steps(scope, &b.body));
                    self.steps(scope, else_body);
                }
                StepKind::Loop { mode, body, .. } => {
                    if let LoopMode::Counted { var, from, to, step } = mode {
                        let of = [from, to, step].into_iter().flat_map(|e| self.of(scope, e)).collect();
                        self.add(scope, var, of);
                    }
                    self.steps(scope, body);
                }
                StepKind::Call { subroutine, args, bind } => {
                    for (name, arg) in args {
                        let of = self.arg(scope, arg);
                        self.values.entry((subroutine.clone(), name.clone())).or_default().extend(of);
                    }
                    if let Some(bind) = bind {
                        let of = self.returned.get(subroutine).cloned().unwrap_or_default();
                        self.add(scope, bind, of);
                    }
                }
                StepKind::Return { expr: Some(expr) } => {
                    let of = self.of(scope, expr);
                    self.returned.entry(scope.to_owned()).or_default().extend(of);
                }
                _ => {}
            }
        }
    }
}

/// The inputs that reach each argument of each step that sends a command. `bound` are the parameters that whoever
/// started the run gave a value; one that keeps its default is no input.
pub fn reaching(program: &Program, bound: &BTreeSet<String>) -> BTreeMap<Uuid7, BTreeMap<String, Inputs>> {
    let mut known = Known::default();
    let text = |d: &crate::fmt::Opaque| if let Some(CValue::Str(s)) = d.get("name") { Some(s.clone()) } else { None };
    for name in program.variables.iter().map(|v| v.name.clone()) {
        known.values.insert((String::new(), name), Inputs::new());
    }
    for name in program.params.iter().filter_map(text).filter(|p| bound.contains(p)) {
        known.values.insert((String::new(), name.clone()), Inputs::from([name]));
    }
    // A step can come before the one that gives it a value, in a loop or by a jump. The sets only grow.
    loop {
        let before = known.clone();
        known.steps("", &program.main);
        program.subroutines.iter().for_each(|s| known.steps(&s.name, &s.body));
        if known == before {
            break;
        }
    }
    let mut out = BTreeMap::new();
    invokes("", &program.main, &known, &mut out);
    program.subroutines.iter().for_each(|s| invokes(&s.name, &s.body, &known, &mut out));
    out
}

fn invokes(scope: &str, steps: &[Step], known: &Known, out: &mut BTreeMap<Uuid7, BTreeMap<String, Inputs>>) {
    for step in steps {
        match &step.kind {
            StepKind::Invoke { args, .. } => {
                let of = args.iter().map(|(name, arg)| (name.clone(), known.arg(scope, arg)));
                let of: BTreeMap<String, Inputs> = of.filter(|(_, inputs)| !inputs.is_empty()).collect();
                if !of.is_empty() {
                    out.insert(step.step_id, of);
                }
            }
            StepKind::If { branches, else_body } => {
                branches.iter().for_each(|b| invokes(scope, &b.body, known, out));
                invokes(scope, else_body, known, out);
            }
            StepKind::Loop { body, .. } => invokes(scope, body, known, out),
            _ => {}
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn an_expression_reads_names_and_no_texts_or_members() {
        let read = |e: &str| names(e).into_iter().collect::<Vec<_>>().join(" ");
        assert_eq!(read("a + b.c * 2"), "2 a b");
        assert_eq!(read(r#"concat("a \" b", x, 'y')"#), "concat x");
        assert_eq!(read(r#""\\" + z"#), "z");
        assert_eq!(read("größe_1"), "größe_1");
    }

    #[test]
    fn an_input_is_followed_over_variables_loops_answers_and_calls() {
        let id = |n: u8| format!("0190d000-0000-7000-8000-0000000000{n:02}");
        let send = |n: u8, expr: &str| {
            format!(
                r#"{{"kind":"invoke","step_id":"{}","command":"a.b","major":1,"args":{{"v":{{"expr":"{expr}"}},"w":{{"literal":"p"}}}}}}"#,
                id(n)
            )
        };
        let set = |n: u8, var: &str, expr: &str| {
            format!(r#"{{"kind":"assign","step_id":"{}","var":"{var}","expr":"{expr}"}}"#, id(n))
        };
        let main = [
            send(1, "p"),
            send(2, "kept"),
            send(3, "late"),
            set(4, "late", "x + 1"),
            set(5, "x", "p"),
            format!(
                r#"{{"kind":"operator","step_id":"{}","descriptor":{{"format":"operator-v1","prompt":"?","fields":[{{"name":"gap","label":"G","response":"text"}}]}}}}"#,
                id(6)
            ),
            send(7, "gap + q"),
            format!(
                r#"{{"kind":"call","step_id":"{}","subroutine":"s","args":{{"in":{{"expr":"q"}}}},"bind":"back"}}"#,
                id(8)
            ),
            send(9, "back"),
        ]
        .join(",");
        let body = [send(10, "in"), format!(r#"{{"kind":"return","step_id":"{}","expr":"in"}}"#, id(11))].join(",");
        let names = |all: &[&str]| {
            let one = |n: &&str| format!(r#"{{"name":"{n}","type":"string"}}"#);
            all.iter().map(one).collect::<Vec<_>>().join(",")
        };
        let text = format!(
            r#"{{"format":"fid-program","format_version":1,"program_id":"{}","meta":{{}},"params":[{}],"variables":[{}],"subroutines":[{{"name":"s","params":[{}],"body":[{body}]}}],"main":[{main}]}}"#,
            id(99),
            names(&["p", "q", "kept"]),
            names(&["x", "late", "gap"]),
            names(&["in"]),
        );
        let bytes = fid_canon::to_canonical_bytes(&fid_canon::parse(text.as_bytes()).unwrap()).unwrap();
        let program = Program::parse(&bytes).unwrap();
        let found = reaching(&program, &["p", "q"].map(str::to_owned).into());
        let of = |n: u8| {
            let step = found.get(&Uuid7::parse(&id(n)).unwrap());
            let args =
                step.map(|s| s.iter().map(|(k, v)| (k.as_str(), v.iter().cloned().collect::<Vec<_>>().join(" "))));
            args.map(Iterator::collect::<Vec<_>>).unwrap_or_default()
        };
        assert_eq!(of(1), [("v", "p".to_owned())]);
        assert_eq!(of(2), []);
        assert_eq!(of(3), [("v", "p".to_owned())]);
        assert_eq!(of(7), [("v", format!("answer:{} q", id(6)))]);
        assert_eq!(of(9), [("v", "q".to_owned())]);
        assert_eq!(of(10), [("v", "q".to_owned())]);
    }
}
