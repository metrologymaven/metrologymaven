//! Structural edits: wrap a run of steps, extract it into a subroutine, rename a variable.
//! Spec node `AUTO.PROG.EDIT.REFACT`.
//!
//! Names resolve as `AUTO.PROG.EXPR.TYPES` and the interpreter resolve them: program parameters
//! and variables are seen everywhere; a `bind` declares its name for the rest of its block; a
//! counted loop declares its variable in its body; a subroutine sees the globals and its own
//! names. An inner declaration hides an outer one.

use super::ops::listed;
use super::{invalid, EditError, Edited, NewIds};
use crate::expr::syntax::{parse_expr, Expr, ExprKind, Name, Span};
use crate::expr::types::visible_types;
use crate::fmt::{Arg, Branch, LoopMode, Program, Step, StepKind, Subroutine, Uuid7, VarDecl};
use fid_canon::CValue;
use fid_registry::{Manifest, QuantityCatalogue};
use std::collections::{BTreeMap, BTreeSet};

/// The step that takes a run of steps as its body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wrapper {
    Loop { mode: LoopMode, max_iterations: u32 },
    If { cond: String },
}

impl Wrapper {
    /// Reads the stored form of a `loop` or `if` step without its ID and body:
    /// `{"kind":"loop","mode":"counted","var","from","to","step","max_iterations"}` (`step` may be
    /// left out: 1), `{"kind":"loop","mode":"while","cond","max_iterations"}` or
    /// `{"kind":"if","cond"}`.
    pub fn from_value(v: &CValue) -> Result<Wrapper, EditError> {
        let CValue::Obj(o) = v else { return Err(invalid("a wrapper is an object")) };
        let text = |k: &str| match o.get(k) {
            Some(CValue::Str(s)) => Ok(s.clone()),
            _ => Err(invalid(format!("the wrapper needs {k}"))),
        };
        let only = |keys: &[&str]| match o.keys().find(|k| !keys.contains(&k.as_str())) {
            Some(k) => Err(invalid(format!("the wrapper has no field {k:?}"))),
            None => Ok(()),
        };
        if text("kind")? == "if" {
            only(&["cond", "kind"])?;
            return Ok(Wrapper::If { cond: text("cond")? });
        }
        let max_iterations = match o.get("max_iterations") {
            Some(CValue::Num(n)) if n.fract() == 0.0 && (1.0..=f64::from(u32::MAX)).contains(n) => *n as u32,
            _ => return Err(invalid("a loop needs max_iterations")),
        };
        let mode = match (text("kind")?.as_str(), text("mode")?.as_str()) {
            ("loop", "counted") => {
                only(&["from", "kind", "max_iterations", "mode", "step", "to", "var"])?;
                let step = if o.contains_key("step") { text("step")? } else { "1".to_owned() };
                LoopMode::Counted { var: text("var")?, from: text("from")?, to: text("to")?, step }
            }
            ("loop", "while") => {
                only(&["cond", "kind", "max_iterations", "mode"])?;
                LoopMode::While { cond: text("cond")? }
            }
            _ => return Err(invalid("a wrapper is a loop (counted or while) or an if")),
        };
        Ok(Wrapper::Loop { mode, max_iterations })
    }
}

// ------------------------------------------------------------------ runs of steps

fn bodies(kind: &mut StepKind) -> Vec<&mut Vec<Step>> {
    match kind {
        StepKind::If { branches, else_body } => {
            branches.iter_mut().map(|b| &mut b.body).chain(std::iter::once(else_body)).collect()
        }
        StepKind::Loop { body, .. } => vec![body],
        _ => Vec::new(),
    }
}

fn walk<'a>(steps: &'a [Step], f: &mut dyn FnMut(&'a Step)) {
    for s in steps {
        f(s);
        match &s.kind {
            StepKind::If { branches, else_body } => {
                branches.iter().for_each(|b| walk(&b.body, f));
                walk(else_body, f);
            }
            StepKind::Loop { body, .. } => walk(body, f),
            _ => {}
        }
    }
}

/// The block that holds `id`, and where.
fn block_of(steps: &mut Vec<Step>, id: Uuid7) -> Option<(&mut Vec<Step>, usize)> {
    if let Some(i) = steps.iter().position(|s| s.step_id == id) {
        return Some((steps, i));
    }
    steps.iter_mut().flat_map(|s| bodies(&mut s.kind)).find_map(|b| block_of(b, id))
}

/// A contiguous run of sibling steps.
struct Run {
    /// Every step of the run, with the steps inside it.
    inside: BTreeSet<Uuid7>,
    first: Uuid7,
    len: usize,
    /// The sibling after the run.
    next: Option<Uuid7>,
    has_return: bool,
}

impl Run {
    fn of(program: &mut Program, steps: &[Uuid7]) -> Result<Run, EditError> {
        let set = listed(program, steps)?;
        let first = program.step_ids().into_iter().find(|s| set.contains(s)).ok_or(EditError::NotContiguous)?;
        let (block, at) = locate(program, first)?;
        let run = block.get(at..at.saturating_add(set.len())).ok_or(EditError::NotContiguous)?;
        if !run.iter().all(|s| set.contains(&s.step_id)) {
            return Err(EditError::NotContiguous);
        }
        let (mut inside, mut has_return) = (BTreeSet::new(), false);
        walk(run, &mut |s| {
            inside.insert(s.step_id);
            has_return |= matches!(s.kind, StepKind::Return { .. });
        });
        let next = block.get(at.saturating_add(set.len())).map(|s| s.step_id);
        let run = Run { inside, first, len: set.len(), next, has_return };
        run.no_jump_crosses(program)?;
        Ok(run)
    }

    /// A label belongs to its subroutine (or `main`).
    fn no_jump_crosses(&self, program: &Program) -> Result<(), EditError> {
        for body in std::iter::once(&program.main).chain(program.subroutines.iter().map(|s| &s.body)) {
            let (mut labels, mut jumps) = (BTreeMap::new(), Vec::new());
            walk(body, &mut |s| match &s.kind {
                StepKind::Label { name } => {
                    labels.insert(name, s.step_id);
                }
                StepKind::Jump { label, .. } => jumps.push((s.step_id, label)),
                _ => {}
            });
            for (jump, label) in jumps {
                let lands_inside = labels.get(label).is_some_and(|t| self.inside.contains(t));
                if lands_inside != self.inside.contains(&jump) {
                    return Err(EditError::JumpCrossesBoundary(jump));
                }
            }
        }
        Ok(())
    }

    /// Puts what `make` builds from the run in the run's place.
    fn replace(&self, program: &mut Program, make: impl FnOnce(Vec<Step>) -> Step) -> Result<(), EditError> {
        let (block, at) = locate(program, self.first)?;
        let run: Vec<Step> = block.drain(at..at.saturating_add(self.len)).collect();
        block.insert(at, make(run));
        Ok(())
    }
}

fn locate(program: &mut Program, id: Uuid7) -> Result<(&mut Vec<Step>, usize), EditError> {
    std::iter::once(&mut program.main)
        .chain(program.subroutines.iter_mut().map(|s| &mut s.body))
        .find_map(|b| block_of(b, id))
        .ok_or(EditError::UnknownStep(id))
}

fn done(program: Program, changed: Vec<Uuid7>, new_ids: Vec<Uuid7>) -> Result<Edited, EditError> {
    program.to_canonical().map_err(invalid)?;
    Ok(Edited { program, changed, new_ids })
}

/// Puts `steps`, a contiguous run of siblings, into a new loop or `if` step in their place.
pub fn wrap_steps(program: &Program, steps: &[Uuid7], wrapper: Wrapper, ids: NewIds<'_>) -> Result<Edited, EditError> {
    let mut p = program.clone();
    let run = Run::of(&mut p, steps)?;
    let step_id = ids().map_err(EditError::Ids)?;
    run.replace(&mut p, |body| {
        let kind = match wrapper {
            Wrapper::Loop { mode, max_iterations } => StepKind::Loop { mode, max_iterations, body },
            Wrapper::If { cond } => StepKind::If { branches: vec![Branch { cond, body }], else_body: Vec::new() },
        };
        Step { step_id, kind }
    })?;
    done(p, vec![step_id], vec![step_id])
}

// ------------------------------------------------------------------ names

/// What declares a name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Decl {
    /// A program parameter or variable.
    Global(String),
    /// A parameter of subroutine `n`.
    Param(usize, String),
    /// The `bind` of an `invoke` or `call`, or the variable of a counted loop.
    Step(Uuid7),
}

/// One use of a name.
#[derive(Debug, Clone, PartialEq)]
struct Use {
    step: Uuid7,
    name: String,
    /// `None` for a name nothing declares.
    decl: Option<Decl>,
    /// An `assign` to it.
    written: bool,
    /// Whether the probed name is visible here.
    sees: bool,
}

#[derive(Default)]
struct Names<'a> {
    probe: &'a str,
    frames: Vec<BTreeMap<String, Decl>>,
    uses: Vec<Use>,
    /// Each declaring step, its name, and whether the probed name is visible or already declared
    /// in that block.
    declared: Vec<(Uuid7, String, bool)>,
    /// Names declared twice in one block.
    twice: Vec<String>,
}

/// Resolves every name of `program`; `probe` is the name [`Use::sees`] is about.
fn resolve<'a>(program: &Program, probe: &'a str) -> Names<'a> {
    let mut n = Names { probe, ..Names::default() };
    let param = |p: &crate::fmt::Opaque| match p.get("name") {
        Some(CValue::Str(s)) => Some(s.clone()),
        _ => None,
    };
    let globals = program.params.iter().filter_map(param).chain(program.variables.iter().map(|v| v.name.clone()));
    n.frames.push(globals.map(|g| (g.clone(), Decl::Global(g))).collect());
    n.block(&program.main, BTreeMap::new());
    for (i, sub) in program.subroutines.iter().enumerate() {
        let frame = sub.params.iter().map(|p| (p.name.clone(), Decl::Param(i, p.name.clone()))).collect();
        n.block(&sub.body, frame);
    }
    n
}

impl Names<'_> {
    fn look(&self, name: &str) -> Option<&Decl> {
        self.frames.iter().rev().find_map(|f| f.get(name))
    }

    fn used(&mut self, step: Uuid7, name: &str, written: bool) {
        let (decl, sees) = (self.look(name).cloned(), self.look(self.probe).is_some());
        self.uses.push(Use { step, name: name.to_owned(), decl, written, sees });
    }

    fn declare(&mut self, step: Uuid7, name: &str) {
        self.declared.push((step, name.to_owned(), self.look(self.probe).is_some()));
        if let Some(f) = self.frames.last_mut() {
            if f.contains_key(name) {
                self.twice.push(name.to_owned());
            } else {
                f.insert(name.to_owned(), Decl::Step(step));
            }
        }
    }

    fn block(&mut self, steps: &[Step], frame: BTreeMap<String, Decl>) {
        self.frames.push(frame);
        for s in steps {
            for src in sources(&s.kind) {
                for (name, _) in idents(src) {
                    self.used(s.step_id, &name, false);
                }
            }
            match &s.kind {
                StepKind::Assign { var, .. } => self.used(s.step_id, var, true),
                StepKind::Invoke { bind: Some(b), .. } | StepKind::Call { bind: Some(b), .. } => {
                    self.declare(s.step_id, b);
                }
                StepKind::If { branches, else_body } => {
                    branches.iter().for_each(|b| self.block(&b.body, BTreeMap::new()));
                    self.block(else_body, BTreeMap::new());
                }
                StepKind::Loop { mode, body, .. } => {
                    let mut frame = BTreeMap::new();
                    if let LoopMode::Counted { var, .. } = mode {
                        self.declared.push((s.step_id, var.clone(), self.look(self.probe).is_some()));
                        frame.insert(var.clone(), Decl::Step(s.step_id));
                    }
                    self.block(body, frame);
                }
                _ => {}
            }
        }
        self.frames.pop();
    }
}

/// The expression sources of a step itself, not of the steps inside it.
pub(crate) fn sources(kind: &StepKind) -> Vec<&str> {
    match kind {
        StepKind::Invoke { args, .. } | StepKind::Call { args, .. } => args
            .values()
            .filter_map(|a| match a {
                Arg::Expr(e) => Some(e.as_str()),
                Arg::Literal(_) => None,
            })
            .collect(),
        StepKind::Assign { expr, .. } => vec![expr],
        StepKind::If { branches, .. } => branches.iter().map(|b| b.cond.as_str()).collect(),
        StepKind::Loop { mode: LoopMode::Counted { from, to, step, .. }, .. } => vec![from, to, step],
        StepKind::Loop { mode: LoopMode::While { cond }, .. } => vec![cond],
        StepKind::Return { expr } => expr.as_deref().into_iter().collect(),
        StepKind::Jump { cond, .. } => cond.as_deref().into_iter().collect(),
        StepKind::Label { .. } | StepKind::Operator { .. } | StepKind::Comment { .. } => Vec::new(),
    }
}

/// [`sources`], to change them.
fn sources_mut(kind: &mut StepKind) -> Vec<&mut String> {
    match kind {
        StepKind::Invoke { args, .. } | StepKind::Call { args, .. } => args
            .values_mut()
            .filter_map(|a| match a {
                Arg::Expr(e) => Some(e),
                Arg::Literal(_) => None,
            })
            .collect(),
        StepKind::Assign { expr, .. } => vec![expr],
        StepKind::If { branches, .. } => branches.iter_mut().map(|b| &mut b.cond).collect(),
        StepKind::Loop { mode: LoopMode::Counted { from, to, step, .. }, .. } => vec![from, to, step],
        StepKind::Loop { mode: LoopMode::While { cond }, .. } => vec![cond],
        StepKind::Return { expr } => expr.iter_mut().collect(),
        StepKind::Jump { cond, .. } => cond.iter_mut().collect(),
        StepKind::Label { .. } | StepKind::Operator { .. } | StepKind::Comment { .. } => Vec::new(),
    }
}

/// The names a source reads, in order, with their places. A source that does not parse reads none
/// (`program.check@1` reports it).
fn idents(src: &str) -> Vec<(String, Span)> {
    let mut out = Vec::new();
    let parsed = parse_expr(src);
    let mut stack: Vec<&Expr> = parsed.iter().collect();
    while let Some(e) = stack.pop() {
        match &e.kind {
            ExprKind::Ident(n) => out.push((n.as_str().to_owned(), e.span)),
            ExprKind::Field(a, _) | ExprKind::Unary(_, a) => stack.push(a),
            ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) => stack.extend([a.as_ref(), b]),
            ExprKind::Cond(a, b, c) => stack.extend([a.as_ref(), b, c]),
            ExprKind::Call(_, args) => stack.extend(args),
            ExprKind::Int(_) | ExprKind::Dec(_) | ExprKind::Qty(..) | ExprKind::Str(_) | ExprKind::Bool(_) => {}
        }
    }
    out.sort_by_key(|(_, s)| s.start);
    out
}

/// Moves `steps`, a contiguous run of siblings, into a new subroutine `name` and calls it in their
/// place. The variables the run reads and does not declare become its parameters; the one name it
/// declares that is read after it, if any, is its return value.
pub fn extract_subroutine(
    program: &Program,
    steps: &[Uuid7],
    name: &str,
    manifest: &Manifest,
    catalogue: &dyn QuantityCatalogue,
    ids: NewIds<'_>,
) -> Result<Edited, EditError> {
    if program.subroutines.iter().any(|s| s.name == name) {
        return Err(EditError::NameConflict(name.to_owned()));
    }
    let mut p = program.clone();
    let run = Run::of(&mut p, steps)?;
    if run.has_return {
        return Err(invalid("a return in the run would only end the subroutine"));
    }
    let names = resolve(program, "");
    let (mut reads, mut outputs) = (BTreeSet::new(), BTreeSet::new());
    for u in &names.uses {
        let (inside, by) = (run.inside.contains(&u.step), u.decl.as_ref());
        let declared_inside = matches!(by, Some(Decl::Step(s)) if run.inside.contains(s));
        match by {
            None | Some(Decl::Global(_)) => {}
            Some(_) if inside && !declared_inside => {
                if u.written {
                    let text = format!("the run assigns {}, which a subroutine cannot give back", u.name);
                    return Err(invalid(text));
                }
                reads.insert(u.name.clone());
            }
            Some(_) if !inside && declared_inside => {
                outputs.insert(u.name.clone());
            }
            Some(_) => {}
        }
    }
    if outputs.len() > 1 {
        return Err(EditError::MultipleOutputs(outputs.into_iter().collect()));
    }
    let typed = |step: Uuid7, name: &String| {
        let found = visible_types(program, manifest, catalogue, step).remove(name).flatten();
        found.ok_or_else(|| invalid(format!("{name} has no type a subroutine can declare")))
    };
    let params = reads.iter().map(|n| Ok(VarDecl { name: n.clone(), ty: typed(run.first, n)? }));
    let params = params.collect::<Result<Vec<_>, EditError>>()?;
    let output = outputs.pop_first();
    let returns = match (&output, run.next) {
        (Some(n), Some(next)) => Some(typed(next, n)?),
        _ => None,
    };
    let call = ids().map_err(EditError::Ids)?;
    let mut new_ids = vec![call];
    let mut tail = Vec::new();
    if let Some(n) = &output {
        let step_id = ids().map_err(EditError::Ids)?;
        new_ids.push(step_id);
        tail.push(Step { step_id, kind: StepKind::Return { expr: Some(n.clone()) } });
    }
    let args = reads.iter().map(|n| (n.clone(), Arg::Expr(n.clone()))).collect();
    let mut body = Vec::new();
    run.replace(&mut p, |steps| {
        body = steps;
        Step { step_id: call, kind: StepKind::Call { subroutine: name.to_owned(), args, bind: output } }
    })?;
    body.append(&mut tail);
    p.subroutines.push(Subroutine { name: name.to_owned(), params, returns, body });
    // A parameter and a name the run declares may now meet in one block.
    if let Some(n) = resolve(&p, "").twice.into_iter().find(|n| !names.twice.contains(n)) {
        return Err(EditError::NameConflict(n));
    }
    done(p, new_ids.clone(), new_ids)
}

/// Renames the variable `old`, declared by `declaration` (the step whose `bind` or loop variable it
/// is; `None` for a program variable), and every use of it.
pub fn rename_variable(
    program: &Program,
    declaration: Option<Uuid7>,
    old: &str,
    new: &str,
) -> Result<Edited, EditError> {
    if Name::new(new).is_none() {
        return Err(invalid("the new name is no identifier"));
    }
    let names = resolve(program, new);
    let decl = match declaration {
        Some(step) => {
            listed(program, &[step])?;
            let found = names.declared.iter().find(|(s, n, _)| *s == step && n == old);
            let (_, _, sees) = found.ok_or_else(|| invalid(format!("the step does not declare {old}")))?;
            if *sees {
                return Err(EditError::NameConflict(new.to_owned()));
            }
            Decl::Step(step)
        }
        None if program.variables.iter().any(|v| v.name == old) => Decl::Global(old.to_owned()),
        None => {
            return Err(invalid(format!("the program has no variable {old}; a parameter is part of its interface")))
        }
    };
    let global_taken =
        declaration.is_none() && resolve(program, "").frames.first().is_some_and(|f| f.contains_key(new));
    if global_taken || names.uses.iter().any(|u| u.sees && u.decl.as_ref() == Some(&decl)) {
        return Err(EditError::NameConflict(new.to_owned()));
    }
    // The uses to change, by step: which of the step's uses, counted in order.
    let mut places: BTreeMap<Uuid7, Vec<bool>> = BTreeMap::new();
    for u in &names.uses {
        places.entry(u.step).or_default().push(u.decl.as_ref() == Some(&decl));
    }
    let mut p = program.clone();
    let mut changed = BTreeSet::new();
    let blocks = std::iter::once(&mut p.main).chain(p.subroutines.iter_mut().map(|s| &mut s.body));
    for b in blocks {
        rename_in(b, &places, declaration, new, &mut changed);
    }
    if declaration.is_none() {
        p.variables.iter_mut().filter(|v| v.name == old).for_each(|v| v.name = new.to_owned());
    }
    // Every other name must still mean what it meant.
    let after = resolve(&p, "");
    let renamed = |d: &Option<Decl>| match d {
        Some(Decl::Global(g)) if declaration.is_none() && g == old => Some(Decl::Global(new.to_owned())),
        d => d.clone(),
    };
    let same = names.uses.len() == after.uses.len()
        && names.uses.iter().zip(&after.uses).all(|(a, b)| renamed(&a.decl) == b.decl)
        && names.twice.len() == after.twice.len();
    if !same {
        return Err(EditError::NameConflict(new.to_owned()));
    }
    let order = program.step_ids().into_iter().filter(|s| changed.contains(s)).collect();
    done(p, order, Vec::new())
}

fn rename_in(
    steps: &mut [Step],
    places: &BTreeMap<Uuid7, Vec<bool>>,
    declaration: Option<Uuid7>,
    new: &str,
    changed: &mut BTreeSet<Uuid7>,
) {
    for s in steps {
        let mut hits = places.get(&s.step_id).map(Vec::as_slice).unwrap_or_default().iter();
        for src in sources_mut(&mut s.kind) {
            let found: Vec<Span> =
                idents(src).into_iter().filter(|_| hits.next() == Some(&true)).map(|(_, span)| span).collect();
            for span in found.into_iter().rev() {
                src.replace_range(span.start..span.end, new);
                changed.insert(s.step_id);
            }
        }
        let own = declaration == Some(s.step_id);
        match &mut s.kind {
            StepKind::Assign { var, .. } if hits.next() == Some(&true) => {
                *var = new.to_owned();
                changed.insert(s.step_id);
            }
            StepKind::Invoke { bind: Some(b), .. } | StepKind::Call { bind: Some(b), .. } if own => {
                *b = new.to_owned();
                changed.insert(s.step_id);
            }
            StepKind::Loop { mode: LoopMode::Counted { var, .. }, .. } if own => {
                *var = new.to_owned();
                changed.insert(s.step_id);
            }
            _ => {}
        }
        for b in bodies(&mut s.kind) {
            rename_in(b, places, declaration, new, changed);
        }
    }
}
