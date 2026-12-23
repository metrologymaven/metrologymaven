//! Whether every element a program names is its own or declared as shared: the part of
//! `program.check@1` that keeps a run off the recorded part (decision D-080, [`crate::interp::links`]).
//!
//! - [`BAD_LINKS`]: `meta` is malformed, or a link names a step that is no `invoke` of the program.
//! - [`FOREIGN_ELEMENT`]: an identity that is neither linked nor shared, in a literal, an
//!   expression, a parameter's default or a variant; or one in a place no link can replace.
//! - [`ELEMENT_NOT_READY`]: a linked identity is used where the step that makes it has not run on
//!   **every** path. Deleting that step, moving it later or putting it into a branch or a loop
//!   breaks the link, and this says so.
//!
//! **Names.** Some commands also find a stage, a layer, a group or a frame by its name ([`NAMED`]).
//! There a text that is no identity is a name: it must be shared, or given earlier by a step that
//! makes such a thing. A name an expression computes is checked when the step is sent.
//!
//! **Stages** (decision D-099). `active` is the run's own stage, and so is the stage the steps were
//! recorded in ([`crate::stage::RecordedStage`]) where a `stage` or `stages` argument names it. An
//! import takes no other one ([`STAGE_READ_ONLY`]) and an export neither ([`NOT_STAGE_BOUND`]).
//!
//! **Files.** A step may read what an earlier one writes ([`crate::interp::links::FileLink`]). It is
//! the run's own file only while the earlier step has certainly run and still writes the recorded
//! target; anywhere else that handle is the recorded part's file ([`STALE_FILE`]). The two handles may
//! differ in the root and in the folders, but not in the name of the file; that they lead to one
//! place is for the run to see, which knows the roots. A handle in a call is refused
//! ([`FILE_IN_CALL`]).
//!
//! A **shared** file is the same in every run, so its digest is in the program ([`UNPINNED_FILE`]),
//! and the file of a part is never one ([`NOT_SHAREABLE`]).
//!
//! A file handle (`path_like`) is no element and may hold any text.
//!
//! **Every path.** The steps that have certainly run before a step are the intersection over the
//! control-flow edges into it, the greatest solution over the whole program: a call adds what its
//! subroutine certainly runs, and a subroutine starts with what every one of its calls has.

use crate::flow::{Cfg, EdgeKind, FlowReport, SubId, Target};
use crate::fmt::{Arg, Program, Step, StepKind, Uuid7};
use crate::interp::links::{fixed_identities, identities, identities_in_source, is_identity, Elements, FileLink};
use crate::output::takes_placeholder;
use crate::stage::{is_stage_arg, RecordedStage, ACTIVE, NOT_STAGE_BOUND, STAGE_READ_ONLY};
use fid_canon::CValue;
use fid_registry::{CommandDef, CommandRef, FsEffect, Manifest};
use std::collections::{BTreeMap, BTreeSet};

/// See the module docs.
pub const BAD_LINKS: &str = "bad_links";
/// See the module docs.
pub const FOREIGN_ELEMENT: &str = "foreign_element";
/// See the module docs.
pub const ELEMENT_NOT_READY: &str = "element_not_ready";
/// See the module docs.
pub const STALE_FILE: &str = "stale_file";
/// A file handle is written into a call of a subroutine ([`crate::output::call_files`]).
pub const FILE_IN_CALL: &str = "file_in_call";
/// What a run would show as this part's and is another's: a file of a part ([`crate::output::is_part_file`])
/// among the shared ones, or a recorded result.
pub const NOT_SHAREABLE: &str = "not_shareable";
/// A shared file without its digest in `meta.shared_files`, or with a placeholder in its name: the
/// digest would be another file's.
pub const UNPINNED_FILE: &str = "unpinned_file";
/// More links and steps than the path analysis covers.
pub const TOO_MANY_LINKS: &str = "too_many_links";

/// Largest path analysis, in 64-bit words (128 MiB).
const MAX_WORDS: usize = 16 * 1024 * 1024;

/// One finding: the step, the code and what it names.
pub(crate) type RefDiag = (Option<Uuid7>, &'static str, Vec<String>);

/// The parameters that take the name of a thing in the project, with the commands and parameters
/// that give such a name; `<command>.<parameter>` is the parameter of one command. A command that reads names under another parameter belongs here; a test
/// over the registry fails for a free text it does not know.
pub const NAMED: &[(&str, &[(&str, &str)])] = &[
    ("frame", FRAMES),
    ("group", GROUPS),
    ("lock_frame", FRAMES),
    ("layer", &[("geo.create_layer", "name"), ("geo.rename_layer", "name")]),
    ("parent", FRAMES),
    ("parent_frame", FRAMES),
    ("rps_frame", FRAMES),
    ("run", &[("project.create_run", "label")]),
    ("stage", STAGES),
    ("stages", STAGES),
    ("working_plane", FRAMES),
    ("geo.apply_transform.to", FRAMES),
    ("geo.resolve_transform.from", FRAMES),
    ("geo.resolve_transform.to", FRAMES),
];
const FRAMES: &[(&str, &str)] = &[("align.create_frame", "name"), ("geo.create_frame", "name")];
const GROUPS: &[(&str, &str)] = &[("geo.create_group", "name"), ("geo.rename_group", "name")];
const STAGES: &[(&str, &str)] = &[("project.add_stage", "label")];

/// The names argument `arg` of `command` asks for with `v`, each with the kind it is of (its place in
/// [`NAMED`]'s makers). `stages` may be a range `<first>..<last>`.
///
/// `active` and the recorded stage `own` are the run's own stage and no name to look up.
pub fn asked_names(command: &str, arg: &str, v: &CValue, own: Option<&RecordedStage>) -> Vec<Name> {
    // There it is a name that the caller gives to the evaluation.
    if (command, arg) == ("compare.point_evaluate", "run") {
        return Vec::new();
    }
    let here = |p: &str| p == arg || p.strip_suffix(arg).and_then(|c| c.strip_suffix('.')) == Some(command);
    let (Some((_, makers)), CValue::Str(s)) = (NAMED.iter().find(|(p, _)| here(p)), v) else { return Vec::new() };
    let Some((kind, _)) = makers.first() else { return Vec::new() };
    let parts: Vec<&str> = if arg == "stages" { s.splitn(2, "..").collect() } else { vec![s.as_str()] };
    // `align.set_parent@1` calls it `root`, and knows no frame by its name.
    let root = |t: &str| command == "align.set_parent" && t == "root";
    let world = |t: &str| *makers == FRAMES && (t.eq_ignore_ascii_case("world") || root(t));
    let nil = |t: &str| t.len() >= 32 && t.bytes().all(|b| matches!(b, b'0' | b'-'));
    let mine = |t: &str| {
        let staged = *makers == STAGES;
        (staged || arg == "run") && t == ACTIVE || staged && own.is_some_and(|s| s.is(t))
    };
    let name = |t: &&str| !mine(t) && !is_identity(&t.to_ascii_lowercase()) && !world(t) && !nil(t);
    parts.into_iter().filter(name).map(|t| ((*kind).to_owned(), t.to_owned())).collect()
}

/// A name with the command that first makes its kind.
pub type Name = (String, String);

/// The name that argument `arg` of `command` gives to what the command makes.
pub fn given_name(command: &str, arg: &str, v: &CValue) -> Option<Name> {
    let CValue::Str(s) = v else { return None };
    let makers = NAMED.iter().map(|(_, m)| *m).find(|m| m.contains(&(command, arg)))?;
    Some((makers.first()?.0.to_owned(), s.clone()))
}

/// Whether argument `name` of `def` holds a file handle.
pub fn is_file(def: &CommandDef, name: &str) -> bool {
    let CValue::Obj(schema) = &def.params_schema else { return false };
    let Some(CValue::Obj(props)) = schema.get("properties") else { return false };
    matches!(props.get(name), Some(CValue::Obj(p)) if p.get("path_like") == Some(&CValue::Bool(true)))
}

/// Whether `v` of argument `name` is the recorded stage.
fn is_own_stage(name: &str, v: &CValue, own: Option<&RecordedStage>) -> bool {
    is_stage_arg(name) && matches!((v, own), (CValue::Str(s), Some(own)) if own.is(s))
}

/// The arguments of `def` that may name an element: all but its file handles and the recorded
/// stage `own`.
pub fn naming(def: &CommandDef, args: &BTreeMap<String, CValue>, own: Option<&RecordedStage>) -> CValue {
    let named = args.iter().filter(|(k, v)| !takes_placeholder(def, k) && !is_own_stage(k, v, own));
    CValue::Obj(named.map(|(k, v)| (k.clone(), v.clone())).collect())
}

/// The code of a stage argument that is not the run's own where only that one may be: an import
/// writes into it, and an export shows it as this part's.
pub fn elsewhere(command: &str, arg: &str, v: &CValue, own: Option<&RecordedStage>) -> Option<&'static str> {
    let active = matches!(v, CValue::Str(s) if s == ACTIVE) || *v == CValue::Null;
    if !is_stage_arg(arg) || active || is_own_stage(arg, v, own) {
        None
    } else if command.starts_with("import.") {
        Some(STAGE_READ_ONLY)
    } else {
        command.starts_with("export.").then_some(NOT_STAGE_BOUND)
    }
}

/// What a step names: the identities a link may replace, and those it may not.
fn uses(step: &Step, manifest: &Manifest, own: Option<&RecordedStage>) -> (BTreeSet<String>, BTreeSet<String>) {
    let (mut all, mut fixed) = (BTreeSet::new(), BTreeSet::new());
    match &step.kind {
        StepKind::Invoke { command, major, args, .. } => {
            let def = manifest.commands.get(&CommandRef { id: command.clone(), major: *major });
            for (name, a) in args {
                if let Arg::Literal(v) = a {
                    if !def.is_some_and(|d| takes_placeholder(d, name)) && !is_own_stage(name, v, own) {
                        identities(v, &mut all);
                        fixed_identities(v, &mut fixed);
                    }
                }
            }
        }
        StepKind::Call { args, .. } => args.values().for_each(|a| {
            if let Arg::Literal(v) = a {
                identities(v, &mut all);
                fixed_identities(v, &mut fixed);
            }
        }),
        _ => {}
    }
    for src in crate::edit::refactor::sources(&step.kind) {
        fixed.extend(identities_in_source(src));
    }
    all.extend(fixed.iter().cloned());
    (all, fixed)
}

/// Every finding of `program` (module docs), in document order.
pub(crate) fn check_refs(program: &Program, manifest: &Manifest, flow: &FlowReport) -> Vec<RefDiag> {
    let elements = match Elements::read(&program.meta) {
        Ok(e) => e,
        Err(why) => return vec![(None, BAD_LINKS, vec![why.to_owned()])],
    };
    let mut out = Vec::new();
    let mut steps = Vec::new();
    crate::check::each_step(program, &mut |s| steps.push(s.clone()));
    let invokes: BTreeSet<Uuid7> =
        steps.iter().filter(|s| matches!(s.kind, StepKind::Invoke { .. })).map(|s| s.step_id).collect();
    // A default or a variant is sent when nobody binds another value.
    let files: BTreeSet<&str> = program
        .params
        .iter()
        .filter(|p| p.get("type") == Some(&CValue::Str("data_handle".to_owned())))
        .filter_map(|p| match p.get("name") {
            Some(CValue::Str(n)) => Some(n.as_str()),
            _ => None,
        })
        .collect();
    let named = |v: Option<&CValue>| matches!(v, Some(CValue::Str(n)) if files.contains(n.as_str()));
    for (list, what) in [(&program.params, "parameter"), (program.variants.as_ref().unwrap_or(&Vec::new()), "variant")]
    {
        for p in list.iter().filter(|p| what == "variant" || !named(p.get("name"))) {
            let mut shown = p.clone();
            if let Some(CValue::Obj(binding)) = shown.get_mut("binding") {
                binding.retain(|k, _| !files.contains(k.as_str()));
            }
            let mut found = BTreeSet::new();
            identities(&CValue::Obj(shown), &mut found);
            for id in found.difference(&elements.shared) {
                out.push((None, FOREIGN_ELEMENT, vec![id.clone(), what.to_owned()]));
            }
        }
    }
    // The step, what it names, and the steps of which one must have run.
    let mut wanted: Vec<(Uuid7, String, Vec<Uuid7>)> = Vec::new();
    for p in program.params.iter().chain(program.variants.iter().flatten()) {
        let mut texts = BTreeSet::new();
        crate::interp::links::texts(&CValue::Obj(p.clone()), &mut texts);
        out.extend(texts.into_iter().filter(|t| elements.files.contains_key(t)).map(|t| (None, STALE_FILE, vec![t])));
    }
    let writes = |l: &FileLink| {
        steps.iter().find(|s| s.step_id == l.step).is_some_and(|s| match &s.kind {
            StepKind::Invoke { args, .. } => {
                matches!(args.get(&l.param), Some(Arg::Literal(CValue::Str(t))) if *t == l.target)
            }
            _ => false,
        })
    };
    let last = |handle: &str| handle.rsplit(['/', '\\']).next().map(str::to_owned);
    let same: BTreeSet<&String> = elements
        .files
        .iter()
        .filter(|(read, l)| last(read) == last(&l.target) && writes(l))
        .map(|(read, _)| read)
        .collect();
    for r in crate::output::reads(program, manifest) {
        if elements.shared.contains(&r.file) {
            if crate::output::is_part_file(&r.command.id, &r.param) {
                out.push((Some(r.step), NOT_SHAREABLE, vec![r.file]));
            } else if !elements.pins.contains_key(&r.file) || crate::output::has_placeholder(&r.file) {
                out.push((Some(r.step), UNPINNED_FILE, vec![r.file]));
            }
        }
    }
    out.extend(crate::output::call_files(program).into_iter().map(|(s, name)| (Some(s), FILE_IN_CALL, vec![name])));
    for s in steps.iter().filter(|_| !elements.files.is_empty()) {
        let StepKind::Invoke { command, major, args, .. } = &s.kind else { continue };
        let Some(def) = manifest.commands.get(&CommandRef { id: command.clone(), major: *major }) else { continue };
        for (name, a) in args.iter().filter(|(n, _)| def.fs_effect == FsEffect::ReadRoot && is_file(def, n)) {
            match a {
                Arg::Literal(CValue::Str(read)) => match elements.files.get(read) {
                    Some(l) if same.contains(read) => wanted.push((s.step_id, read.clone(), vec![l.step])),
                    Some(_) => out.push((Some(s.step_id), STALE_FILE, vec![read.clone()])),
                    None => {}
                },
                Arg::Expr(e) if elements.files.keys().any(|read| e.contains(read.as_str())) => {
                    out.push((Some(s.step_id), STALE_FILE, vec![name.clone()]));
                }
                _ => {}
            }
        }
    }
    let mut givers: BTreeMap<Name, Vec<Uuid7>> = BTreeMap::new();
    let literals = |s: &Step| -> Vec<(String, String, CValue)> {
        let StepKind::Invoke { command, args, .. } = &s.kind else { return Vec::new() };
        let literal = |(n, a): (&String, &Arg)| match a {
            Arg::Literal(v) => Some((command.clone(), n.clone(), v.clone())),
            Arg::Expr(_) => None,
        };
        args.iter().filter_map(literal).collect()
    };
    for s in &steps {
        for (command, arg, v) in literals(s) {
            if let Some(name) = given_name(&command, &arg, &v) {
                givers.entry(name).or_default().push(s.step_id);
            }
        }
    }
    for s in &steps {
        let (all, fixed) = uses(s, manifest, elements.stage.as_ref());
        for id in all.difference(&elements.shared) {
            match elements.linked.get(id) {
                Some(l) if !fixed.contains(id) && invokes.contains(&l.step) => {
                    wanted.push((s.step_id, id.clone(), vec![l.step]));
                }
                Some(l) if !fixed.contains(id) => {
                    out.push((Some(s.step_id), ELEMENT_NOT_READY, vec![id.clone(), l.step.to_string()]));
                }
                _ => out.push((Some(s.step_id), FOREIGN_ELEMENT, vec![id.clone()])),
            }
        }
    }
    for s in &steps {
        for (command, arg, v) in literals(s) {
            if let Some(code) = elsewhere(&command, &arg, &v, elements.stage.as_ref()) {
                out.push((Some(s.step_id), code, vec![arg.clone()]));
            }
            for name in asked_names(&command, &arg, &v, elements.stage.as_ref()) {
                match givers.get(&name) {
                    _ if elements.shared.contains(&name.1) => {}
                    Some(by) => wanted.push((s.step_id, name.1, by.clone())),
                    None => out.push((Some(s.step_id), FOREIGN_ELEMENT, vec![name.1])),
                }
            }
        }
    }
    let makers: BTreeSet<Uuid7> = wanted.iter().flat_map(|w| w.2.iter().copied()).collect();
    let Some(ready) = Ready::new(flow, &steps, program, &makers) else {
        out.push((None, TOO_MANY_LINKS, Vec::new()));
        return out;
    };
    for (step, id, by) in wanted {
        if !by.iter().any(|maker| ready.before(step, *maker)) {
            let first = by.first().map(|m| m.to_string());
            out.push((Some(step), ELEMENT_NOT_READY, std::iter::once(id).chain(first).collect()));
        }
    }
    out
}

/// A set of makers.
type Bits = Vec<u64>;

/// Which makers have certainly run before each step.
struct Ready {
    bit: BTreeMap<Uuid7, usize>,
    before: BTreeMap<Uuid7, Bits>,
}

fn meet(a: &mut Bits, b: &Bits) -> bool {
    let mut changed = false;
    for (x, y) in a.iter_mut().zip(b) {
        changed |= *x & *y != *x;
        *x &= *y;
    }
    changed
}

impl Ready {
    fn new(flow: &FlowReport, steps: &[Step], program: &Program, makers: &BTreeSet<Uuid7>) -> Option<Ready> {
        let bit: BTreeMap<Uuid7, usize> = makers.iter().enumerate().map(|(i, m)| (*m, i)).collect();
        let words = makers.len().div_ceil(64);
        if words.saturating_mul(steps.len()) > MAX_WORDS {
            return None;
        }
        let subs: BTreeMap<&str, usize> =
            program.subroutines.iter().enumerate().rev().map(|(i, s)| (s.name.as_str(), i)).collect();
        let callee: BTreeMap<Uuid7, SubId> = steps
            .iter()
            .filter_map(|s| match &s.kind {
                StepKind::Call { subroutine, .. } => Some((s.step_id, SubId::Sub(*subs.get(subroutine.as_str())?))),
                _ => None,
            })
            .collect();
        let (all, none) = (vec![u64::MAX; words], vec![0u64; words]);
        // First what each unit certainly runs by itself, then what has run before each step.
        let mut runs: BTreeMap<SubId, Bits> = flow.cfgs.keys().map(|u| (*u, all.clone())).collect();
        let mut starts: BTreeMap<SubId, Bits> = flow.cfgs.keys().map(|u| (*u, none.clone())).collect();
        let mut before = BTreeMap::new();
        // Callees first, then callers first: only recursion needs more than one round.
        let mut order = callees_first(flow, &callee);
        for whole in [false, true] {
            if whole {
                order.reverse();
                // Main starts with nothing; a subroutine with what all its calls have.
                starts.iter_mut().filter(|(u, _)| **u != SubId::Main).for_each(|(_, b)| b.clone_from(&all));
            }
            loop {
                let mut changed = false;
                for (unit, cfg) in order.iter().filter_map(|u| Some((u, flow.cfgs.get(u)?))) {
                    let start = starts.get(unit).unwrap_or(&none).clone();
                    let (at, end) = unit_before(cfg, &start, &all, &bit, &callee, &runs);
                    if whole {
                        for (step, sub) in cfg.nodes.iter().filter_map(|n| Some((n, callee.get(n)?))) {
                            if let (Some(s), Some(b)) = (starts.get_mut(sub), at.get(step)) {
                                changed |= meet(s, b);
                            }
                        }
                        before.extend(at);
                    } else if let Some(r) = runs.get_mut(unit) {
                        changed |= meet(r, &end);
                    }
                }
                if !changed {
                    break;
                }
            }
        }
        Some(Ready { bit, before })
    }

    fn before(&self, step: Uuid7, maker: Uuid7) -> bool {
        let Some(i) = self.bit.get(&maker) else { return false };
        let word = self.before.get(&step).and_then(|b| b.get(i.checked_div(64)?));
        word.is_some_and(|w| w >> (i % 64) & 1 == 1)
    }
}

/// Every unit after the units it calls, as far as recursion allows.
fn callees_first(flow: &FlowReport, callee: &BTreeMap<Uuid7, SubId>) -> Vec<SubId> {
    let calls = |u: &SubId| -> Vec<SubId> {
        flow.cfgs.get(u).map(|c| c.nodes.iter().filter_map(|n| callee.get(n).copied()).collect()).unwrap_or_default()
    };
    let (mut out, mut seen) = (Vec::new(), BTreeSet::new());
    for root in flow.cfgs.keys() {
        if !seen.insert(*root) {
            continue;
        }
        let mut stack = vec![(*root, calls(root))];
        while let Some((unit, todo)) = stack.last_mut() {
            match todo.pop() {
                Some(next) if seen.insert(next) => stack.push((next, calls(&next))),
                Some(_) => {}
                None => {
                    out.push(*unit);
                    stack.pop();
                }
            }
        }
    }
    out
}

/// The makers before every step of a unit that starts with `start`, and at its end.
fn unit_before(
    cfg: &Cfg,
    start: &Bits,
    all: &Bits,
    bit: &BTreeMap<Uuid7, usize>,
    callee: &BTreeMap<Uuid7, SubId>,
    runs: &BTreeMap<SubId, Bits>,
) -> (BTreeMap<Uuid7, Bits>, Bits) {
    let mut at: BTreeMap<Uuid7, Bits> = cfg.nodes.iter().map(|n| (*n, all.clone())).collect();
    let mut end = all.clone();
    let arrive = |to: Target, bits: &Bits, at: &mut BTreeMap<Uuid7, Bits>, end: &mut Bits| match to {
        Target::Step(s) => at.get_mut(&s).is_some_and(|b| meet(b, bits)),
        Target::Exit => meet(end, bits),
        Target::Entry(_) => false,
    };
    arrive(cfg.entry, start, &mut at, &mut end);
    loop {
        let mut changed = false;
        for e in cfg.edges.iter().filter(|e| e.kind != EdgeKind::Call) {
            let Some(mut after) = at.get(&e.from).cloned() else { continue };
            if let Some(i) = bit.get(&e.from) {
                if let Some(w) = after.get_mut(i / 64) {
                    *w |= 1 << (i % 64);
                }
            }
            if let Some(r) = callee.get(&e.from).and_then(|u| runs.get(u)) {
                after.iter_mut().zip(r).for_each(|(a, r)| *a |= r);
            }
            changed |= arrive(e.to, &after, &mut at, &mut end);
        }
        if !changed {
            return (at, end);
        }
    }
}
