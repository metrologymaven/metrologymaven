//! Recorded files become program parameters (spec node `AUTO.REC.LIFT.PASS`).
//!
//! [`lift`] turns every distinct file a recorded step reads into one declared `data_handle`
//! parameter whose default is the recorded handle, and every use into a reference to it. Bound to
//! another file, the same program then runs on the next part. A data handle is a literal string of
//! a `path_like` parameter of a command that reads files (`fs_effect` `read_root`).
//!
//! A file that a step **writes** stays a literal, and `-{run}` goes before its extension unless it
//! has a placeholder already ([`fid_program::output`]): an export never replaces a file, so a fixed
//! name would let the program run once. A step that reads what an earlier one wrote gets the same name
//! and is no input. Neither is a file that every run shares, such as a column map. A folder keeps its name: the command names the files in it.
//!
//! Parameters are named `input_1`, `input_2`, ... in order of first use, skipping every name the
//! program already uses; a handle that is already the default of a `data_handle` parameter uses
//! that one. So lifting twice changes nothing more.
//!
//! **Identity check.** The lifted program must send exactly the recorded arguments with its
//! default binding. [`LiftReplay`] is that check: [`SameArguments`] compares every step's
//! arguments, defaults put in, with the recorded ones, before the written files get their run. If a step differs the lifting is dropped
//! and the report says `not_identical` at that step. A full exact replay from the start of the
//! range needs `CORE.RPL`'s replay behind the bus.

use crate::draft::{obj, text_of};
use fid_canon::{to_canonical_bytes, CValue};
use fid_program::interp::links::Elements;
use fid_program::output;
use fid_program::refs::is_file;
use fid_program::{Arg, Program, Step, StepKind, Uuid7};
use fid_registry::{CommandDef, CommandRef, FsEffect, Manifest};
use std::collections::{BTreeMap, BTreeSet};

/// One lifted parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lifted {
    pub param: String,
    pub default: String,
    /// The steps that use it, in document order.
    pub uses: Vec<Uuid7>,
}

/// How a lifting ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiftOutcome {
    Lifted,
    /// The first step whose arguments would differ; the program is as before.
    NotIdentical(Uuid7),
}

/// The lift report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiftReport {
    pub lifted: Vec<Lifted>,
    /// Files between steps, written and read, that got the run into their name: step, argument and the new handle.
    pub outputs: Vec<(Uuid7, String, String)>,
    /// Literal arguments left as they are: step and argument, in document order.
    pub unlifted: Vec<(Uuid7, String)>,
    pub outcome: LiftOutcome,
}

fn s(v: &str) -> CValue {
    CValue::Str(v.to_owned())
}

impl LiftReport {
    /// `{"lifted", "outcome", "outputs", "step_id", "unlifted"}`.
    pub fn to_value(&self) -> CValue {
        let lifted = self.lifted.iter().map(|l| {
            let uses = l.uses.iter().map(|u| s(&u.to_string())).collect();
            obj([("default", s(&l.default)), ("param", s(&l.param)), ("uses", CValue::Arr(uses))])
        });
        let unlifted = self.unlifted.iter().map(|(id, p)| obj([("param", s(p)), ("step_id", s(&id.to_string()))]));
        let outputs = self
            .outputs
            .iter()
            .map(|(id, p, file)| obj([("file", s(file)), ("param", s(p)), ("step_id", s(&id.to_string()))]));
        let (outcome, step) = match self.outcome {
            LiftOutcome::Lifted => ("lifted", CValue::Null),
            LiftOutcome::NotIdentical(id) => ("not_identical", s(&id.to_string())),
        };
        obj([
            ("lifted", CValue::Arr(lifted.collect())),
            ("outcome", s(outcome)),
            ("outputs", CValue::Arr(outputs.collect())),
            ("step_id", step),
            ("unlifted", CValue::Arr(unlifted.collect())),
        ])
    }
}

/// Whether the lifted program with its defaults does what the recorded one did.
pub trait LiftReplay {
    /// The first step that would differ.
    fn first_divergent(&self, recorded: &Program, lifted: &Program) -> Option<Uuid7>;
}

/// Compares the arguments of every `invoke`, parameter defaults put in (module docs).
#[derive(Debug, Clone, Copy, Default)]
pub struct SameArguments;

impl LiftReplay for SameArguments {
    fn first_divergent(&self, recorded: &Program, lifted: &Program) -> Option<Uuid7> {
        let (before, after) = (values(recorded), values(lifted));
        let (mut a, mut b) = (Vec::new(), Vec::new());
        each_step(recorded, &mut |s| a.push((s.step_id, arguments(s, &before))));
        each_step(lifted, &mut |s| b.push((s.step_id, arguments(s, &after))));
        let short = a.len().min(b.len());
        let differs = a.iter().zip(&b).find(|(x, y)| x != y).map(|(x, _)| x.0);
        differs.or_else(|| a.get(short).or_else(|| b.get(short)).map(|x| x.0))
    }
}

/// The argument documents of a step: a literal or a known default as canonical JSON, any other
/// expression as its source.
fn arguments(step: &Step, defaults: &BTreeMap<String, CValue>) -> Vec<(String, Vec<u8>)> {
    let StepKind::Invoke { args, .. } = &step.kind else { return Vec::new() };
    let doc = |a: &Arg| match a {
        Arg::Literal(v) => to_canonical_bytes(v).unwrap_or_default(),
        Arg::Expr(e) => match defaults.get(e) {
            Some(v) => to_canonical_bytes(v).unwrap_or_default(),
            None => format!("expr {e}").into_bytes(),
        },
    };
    args.iter().map(|(k, a)| (k.clone(), doc(a))).collect()
}

/// The default of every parameter that has one, by name.
fn values(p: &Program) -> BTreeMap<String, CValue> {
    p.params.iter().filter_map(|d| Some((text_of(d.get("name")?)?.to_owned(), d.get("default")?.clone()))).collect()
}

/// The data-handle parameters with a default, by name.
fn defaults(p: &Program) -> BTreeMap<String, String> {
    let get = |d: &fid_program::Opaque, k: &str| d.get(k).and_then(text_of).map(str::to_owned);
    p.params
        .iter()
        .filter(|d| get(d, "type").as_deref() == Some("data_handle"))
        .filter_map(|d| Some((get(d, "name")?, get(d, "default")?)))
        .collect()
}

/// Calls `f` for every step, in document order.
pub(crate) fn each_step<'a>(p: &'a Program, f: &mut dyn FnMut(&'a Step)) {
    let mut stack: Vec<std::slice::Iter<'a, Step>> = Vec::new();
    for body in std::iter::once(&p.main).chain(p.subroutines.iter().map(|s| &s.body)) {
        stack.push(body.iter());
        while let Some(top) = stack.last_mut() {
            let Some(step) = top.next() else {
                stack.pop();
                continue;
            };
            f(step);
            match &step.kind {
                StepKind::If { branches, else_body } => {
                    stack.push(else_body.iter());
                    stack.extend(branches.iter().rev().map(|b| b.body.iter()));
                }
                StepKind::Loop { body, .. } => stack.push(body.iter()),
                _ => {}
            }
        }
    }
}

/// The mutable walk, in no particular order.
pub(crate) fn each_step_mut(p: &mut Program, f: &mut dyn FnMut(&mut Step)) {
    let mut stack: Vec<&mut Vec<Step>> = vec![&mut p.main];
    stack.extend(p.subroutines.iter_mut().map(|s| &mut s.body));
    while let Some(body) = stack.pop() {
        for step in body {
            f(step);
            match &mut step.kind {
                StepKind::If { branches, else_body } => {
                    stack.push(else_body);
                    stack.extend(branches.iter_mut().map(|b| &mut b.body));
                }
                StepKind::Loop { body, .. } => stack.push(body),
                _ => {}
            }
        }
    }
}

/// Whether `arg` of `def` names a file the command reads.
fn reads_file(def: &CommandDef, arg: &str) -> bool {
    def.fs_effect == FsEffect::ReadRoot && is_file(def, arg)
}

/// The arguments that read a file of `follows`, with its new handle.
fn followed(
    program: &Program,
    manifest: &Manifest,
    follows: &BTreeMap<String, String>,
) -> Vec<(Uuid7, String, String)> {
    let mut out = Vec::new();
    each_step(program, &mut |step| {
        let StepKind::Invoke { command, major, args, .. } = &step.kind else { return };
        let Some(def) = manifest.commands.get(&CommandRef { id: command.clone(), major: *major }) else { return };
        for (name, arg) in args.iter().filter(|(n, _)| reads_file(def, n)) {
            if let Arg::Literal(CValue::Str(read)) = arg {
                out.extend(follows.get(read).map(|file| (step.step_id, name.clone(), file.clone())));
            }
        }
    });
    out
}

/// Every name the program declares.
pub(crate) fn names(p: &Program) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = p.params.iter().filter_map(|d| Some(text_of(d.get("name")?)?.to_owned())).collect();
    out.extend(p.variables.iter().map(|v| v.name.clone()));
    out.extend(p.subroutines.iter().flat_map(|s| s.params.iter().map(|v| v.name.clone())));
    each_step(p, &mut |step| match &step.kind {
        StepKind::Invoke { bind: Some(b), .. } | StepKind::Call { bind: Some(b), .. } => {
            out.insert(b.clone());
        }
        StepKind::Loop { mode: fid_program::LoopMode::Counted { var, .. }, .. } => {
            out.insert(var.clone());
        }
        _ => {}
    });
    out
}

/// Lifts the files `program` reads into parameters (module docs). Returns the program to keep,
/// the steps it rewrote and the report.
pub fn lift(program: &Program, manifest: &Manifest, replay: &dyn LiftReplay) -> (Program, Vec<Uuid7>, LiftReport) {
    // A malformed one is the check's to report; nothing is lifted wrongly for it.
    let mut elements = Elements::read(&program.meta).unwrap_or_default();
    let kept: BTreeSet<String> = elements.files.keys().chain(&elements.shared).cloned().collect();
    let mut taken = names(program);
    let mut by_handle: BTreeMap<String, String> = defaults(program).into_iter().map(|(n, h)| (h, n)).collect();
    let mut lifted: Vec<Lifted> = Vec::new();
    let mut unlifted = Vec::new();
    let mut next = 1u32;
    let mut out = program.clone();
    let mut uses: BTreeMap<(Uuid7, String), String> = BTreeMap::new();
    each_step(program, &mut |step| {
        let StepKind::Invoke { command, major, args, .. } = &step.kind else { return };
        let def = manifest.commands.get(&CommandRef { id: command.clone(), major: *major });
        for (name, arg) in args {
            let Arg::Literal(v) = arg else { continue };
            let handle = match v {
                CValue::Str(h)
                    if def.is_some_and(|d| reads_file(d, name)) && !kept.contains(h) && !output::has_placeholder(h) =>
                {
                    h
                }
                _ => {
                    unlifted.push((step.step_id, name.clone()));
                    continue;
                }
            };
            let param = by_handle.entry(handle.clone()).or_insert_with(|| {
                let mut free = format!("input_{next}");
                while !taken.insert(free.clone()) {
                    next = next.saturating_add(1);
                    free = format!("input_{next}");
                }
                out.params.push(BTreeMap::from([
                    ("default".to_owned(), s(handle)),
                    (
                        "description".to_owned(),
                        s(&format!("The file for {name} of {command}@{major}. Recorded with {handle}")),
                    ),
                    ("name".to_owned(), s(&free)),
                    ("required".to_owned(), CValue::Bool(true)),
                    ("type".to_owned(), s("data_handle")),
                ]));
                free
            });
            uses.insert((step.step_id, name.clone()), param.clone());
            match lifted.iter_mut().find(|l| l.param == *param) {
                Some(l) => l.uses.push(step.step_id),
                None => {
                    lifted.push(Lifted { param: param.clone(), default: handle.clone(), uses: vec![step.step_id] });
                }
            }
        }
    });
    each_step_mut(&mut out, &mut |step| {
        let id = step.step_id;
        if let StepKind::Invoke { args, .. } = &mut step.kind {
            for (name, arg) in args {
                if let Some(param) = uses.get(&(id, name.clone())) {
                    *arg = Arg::Expr(param.clone());
                }
            }
        }
    });
    if let Some(step) = replay.first_divergent(program, &out) {
        let mut all = Vec::new();
        each_step(program, &mut |s| {
            if let StepKind::Invoke { args, .. } = &s.kind {
                let literal = args.iter().filter(|(_, a)| matches!(a, Arg::Literal(_)));
                all.extend(literal.map(|(n, _)| (s.step_id, n.clone())));
            }
        });
        let report = LiftReport {
            lifted: Vec::new(),
            outputs: Vec::new(),
            unlifted: all,
            outcome: LiftOutcome::NotIdentical(step),
        };
        return (program.clone(), Vec::new(), report);
    }
    let mut outputs = Vec::new();
    each_step(program, &mut |step| {
        let StepKind::Invoke { command, major, args, .. } = &step.kind else { return };
        let Some(def) = manifest.commands.get(&CommandRef { id: command.clone(), major: *major }) else { return };
        for (name, arg) in args.iter().filter(|(n, _)| output::names_output(def, n)) {
            if let Arg::Literal(CValue::Str(file)) = arg {
                if !output::has_placeholder(file) {
                    outputs.push((step.step_id, name.clone(), output::per_run(file)));
                }
            }
        }
    });
    // A step that reads such a file reads the one of its own run.
    let mut follows: BTreeMap<String, String> = BTreeMap::new();
    for (id, name, file) in &outputs {
        for (read, link) in elements.files.iter_mut().filter(|(_, l)| l.step == *id && l.param == *name) {
            link.target.clone_from(file);
            follows.insert(read.clone(), output::per_run(read));
        }
    }
    if !follows.is_empty() {
        let files = std::mem::take(&mut elements.files);
        elements.files = files.into_iter().map(|(r, l)| (follows.get(&r).cloned().unwrap_or(r), l)).collect();
        elements.write(&mut out.meta);
        outputs.extend(followed(program, manifest, &follows));
    }
    let renamed: BTreeMap<(Uuid7, &str), &str> =
        outputs.iter().map(|(id, name, file)| ((*id, name.as_str()), file.as_str())).collect();
    each_step_mut(&mut out, &mut |step| {
        let id = step.step_id;
        if let StepKind::Invoke { args, .. } = &mut step.kind {
            let mut new_name = false;
            for (name, arg) in args.iter_mut() {
                if let Some(file) = renamed.get(&(id, name.as_str())) {
                    *arg = Arg::Literal(s(file));
                    new_name = true;
                }
            }
            // A file with a name of its own in every run replaces none, and a run may not allow that.
            if let Some(overwrite) = args.get_mut("overwrite").filter(|_| new_name) {
                *overwrite = Arg::Literal(CValue::Bool(false));
            }
        }
    });
    unlifted.retain(|(id, name)| !renamed.contains_key(&(*id, name.as_str())));
    let steps: BTreeSet<Uuid7> = uses.keys().map(|k| k.0).chain(outputs.iter().map(|o| o.0)).collect();
    (out, steps.into_iter().collect(), LiftReport { lifted, outputs, unlifted, outcome: LiftOutcome::Lifted })
}
