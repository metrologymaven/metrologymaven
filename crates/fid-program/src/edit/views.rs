//! The two read models of a program editor. Spec node `AUTO.PROG.EDIT.VIEWS`.
//!
//! Both are pure functions of the program, the manifest, the diagnostics of `program.check@1` and
//! the provenance tags the caller gives.
//!
//! **Command view.** One [`Row`] per step in document order (`main`, then the subroutines; depth
//! first), with its place in the text form of [`super::Position`], so a row says where to insert.
//!
//! **Summary view.** A list of [`Block`]s in document order, each before the blocks inside it and
//! naming its `parent`. Every step is in the `step_ids` of exactly one block, its innermost one.
//! Within one list of steps a new block starts
//!
//! - at a comment whose text begins with `##`, which gives the block its title;
//! - at an operator step, a loop and an `if`, each a block of its own that ends with the step; a
//!   loop or `if` is the parent of the blocks of its bodies;
//! - at an `invoke` whose command domain or primary element argument differs from the `invoke`
//!   before it in the block. The primary element argument is the first one, by name, that the
//!   command's schema marks `x-ref: element`, or the one called `element`.
//!
//! Each subroutine is a block that holds no step itself. Titles are the `##` text, marked
//! untrusted, or fixed words of this module with command titles of the registry; names chosen in
//! the document (subroutines, labels, variables) are never in a title.

use crate::check::CheckResult;
use crate::fmt::{Arg, LoopMode, Program, Step, StepKind, Uuid7};
use fid_canon::{to_canonical_bytes, CValue};
use fid_registry::{CommandDef, CommandRef, Manifest};
use fid_uuid::{uuid_v5, Uuid};
use std::collections::{BTreeMap, BTreeSet};

/// Rows or blocks of one page (REQ-AUTO.PROG.EDIT.VIEWS-006).
pub const PAGE: usize = 500;

/// Who wrote a step that no person has adopted yet.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Tag {
    /// The principal kind, or `unknown` when nothing records who wrote it.
    pub kind: String,
    /// The principal's ID.
    pub id: Option<String>,
}

impl Tag {
    pub fn to_value(&self) -> CValue {
        obj([("id", self.id.as_deref().map_or(CValue::Null, s)), ("kind", s(&self.kind))])
    }
}

/// What both views are computed from besides the program.
pub struct Facts<'a> {
    pub manifest: &'a Manifest,
    pub check: &'a CheckResult,
    /// The steps no person has adopted.
    pub unadopted: &'a BTreeMap<Uuid7, Tag>,
}

/// A text a reader sees, and whether it comes from the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    pub text: String,
    pub untrusted: bool,
}

impl Text {
    fn to_value(&self) -> CValue {
        obj([("text", s(&self.text)), ("untrusted", CValue::Bool(self.untrusted))])
    }
}

/// One step of the command view.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub step_id: Uuid7,
    /// 0 for a step of `main` or of a subroutine body.
    pub depth: usize,
    /// The step's place, as [`super::Position`] writes it.
    pub at: String,
    pub kind: &'static str,
    /// `name@major` of an `invoke`.
    pub command: Option<String>,
    /// The registry title of the command, or a fixed name of the step kind.
    pub title: String,
    /// Every field of the step besides its command, `bind` and the steps in it:
    /// `{"name", "expr"}`, `{"name", "literal"}` or `{"name", "text"}`.
    pub args: Vec<CValue>,
    pub bind: Option<String>,
    /// The diagnostics of the step, as `program.check@1` reports them.
    pub diagnostics: Vec<CValue>,
    pub provenance: Option<Tag>,
}

impl Row {
    pub fn to_value(&self) -> CValue {
        obj([
            ("args", CValue::Arr(self.args.clone())),
            ("at", s(&self.at)),
            ("bind", self.bind.as_deref().map_or(CValue::Null, s)),
            ("command", self.command.as_deref().map_or(CValue::Null, s)),
            ("depth", CValue::Num(self.depth as f64)),
            ("diagnostics", CValue::Arr(self.diagnostics.clone())),
            ("kind", s(self.kind)),
            ("provenance", self.provenance.as_ref().map_or(CValue::Null, Tag::to_value)),
            ("step_id", s(&self.step_id.to_string())),
            ("title", s(&self.title)),
        ])
    }
}

/// One group of steps of the summary view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// UUIDv5 of the first step and the rule that opened the block, in the program's namespace.
    pub block_id: Uuid,
    pub parent: Option<Uuid>,
    /// `section`, `commands`, `operator`, `loop`, `if` or `subroutine`.
    pub kind: &'static str,
    pub title: Text,
    /// The steps of this block and of no block inside it.
    pub step_ids: Vec<Uuid7>,
    /// Whether a step in it, at any depth, has an error.
    pub has_errors: bool,
    /// Who wrote the unadopted steps in it, at any depth.
    pub provenance: BTreeSet<Tag>,
}

impl Block {
    pub fn to_value(&self) -> CValue {
        obj([
            ("block_id", s(&self.block_id.to_string())),
            ("has_errors", CValue::Bool(self.has_errors)),
            ("kind", s(self.kind)),
            ("parent", self.parent.as_ref().map_or(CValue::Null, |p| s(&p.to_string()))),
            ("provenance", CValue::Arr(self.provenance.iter().map(Tag::to_value).collect())),
            ("step_ids", CValue::Arr(self.step_ids.iter().map(|i| s(&i.to_string())).collect())),
            ("title", self.title.to_value()),
        ])
    }
}

fn s(v: &str) -> CValue {
    CValue::Str(v.to_owned())
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn def_of<'a>(m: &'a Manifest, command: &str, major: u32) -> Option<&'a CommandDef> {
    m.commands.get(&CommandRef { id: command.to_owned(), major })
}

// ------------------------------------------------------------------ command view

/// The command view.
pub fn command_view(program: &Program, facts: &Facts<'_>) -> Vec<Row> {
    let mut diagnostics: BTreeMap<Uuid7, Vec<CValue>> = BTreeMap::new();
    for d in &facts.check.diagnostics {
        if let Some(id) = d.step_id {
            diagnostics.entry(id).or_default().push(d.to_value());
        }
    }
    let mut rows = Rows { facts, diagnostics, out: Vec::new() };
    rows.steps(&program.main, "main", 0);
    for sub in &program.subroutines {
        rows.steps(&sub.body, &format!("sub/{}", sub.name), 0);
    }
    rows.out
}

struct Rows<'a> {
    facts: &'a Facts<'a>,
    diagnostics: BTreeMap<Uuid7, Vec<CValue>>,
    out: Vec<Row>,
}

impl Rows<'_> {
    fn steps(&mut self, steps: &[Step], block: &str, depth: usize) {
        for (i, step) in steps.iter().enumerate() {
            let id = step.step_id;
            let command = match &step.kind {
                StepKind::Invoke { command, major, .. } => Some(format!("{command}@{major}")),
                _ => None,
            };
            let title = step_title(&step.kind, self.facts.manifest);
            let bind = match &step.kind {
                StepKind::Invoke { bind, .. } | StepKind::Call { bind, .. } => bind.clone(),
                _ => None,
            };
            self.out.push(Row {
                step_id: id,
                depth,
                at: format!("{block}:{i}"),
                kind: step.kind.as_str(),
                command,
                title,
                args: fields(&step.kind),
                bind,
                diagnostics: self.diagnostics.remove(&id).unwrap_or_default(),
                provenance: self.facts.unadopted.get(&id).cloned(),
            });
            let inner = depth.saturating_add(1);
            match &step.kind {
                StepKind::If { branches, else_body } => {
                    for (n, b) in branches.iter().enumerate() {
                        self.steps(&b.body, &format!("{id}/branch{n}"), inner);
                    }
                    self.steps(else_body, &format!("{id}/else"), inner);
                }
                StepKind::Loop { body, .. } => self.steps(body, &format!("{id}/body"), inner),
                _ => {}
            }
        }
    }
}

/// The registry title of a step's command, or a fixed name of its kind.
pub fn step_title(kind: &StepKind, m: &Manifest) -> String {
    match kind {
        StepKind::Invoke { command, major, .. } => {
            def_of(m, command, *major).map_or_else(|| "Unknown command".to_owned(), |d| d.title.clone())
        }
        k => kind_title(k).to_owned(),
    }
}

fn kind_title(kind: &StepKind) -> &'static str {
    match kind {
        StepKind::Invoke { .. } => "Command",
        StepKind::Assign { .. } => "Set variable",
        StepKind::If { .. } => "If",
        StepKind::Loop { mode: LoopMode::Counted { .. }, .. } => "Repeat a number of times",
        StepKind::Loop { mode: LoopMode::While { .. }, .. } => "Repeat while",
        StepKind::Call { .. } => "Call subroutine",
        StepKind::Return { .. } => "Return",
        StepKind::Label { .. } => "Label",
        StepKind::Jump { .. } => "Jump",
        StepKind::Operator { .. } => "Ask operator",
        StepKind::Comment { .. } => "Comment",
    }
}

fn fields(kind: &StepKind) -> Vec<CValue> {
    let expr = |name: &str, e: &str| obj([("expr", s(e)), ("name", s(name))]);
    let literal = |name: &str, v: CValue| obj([("literal", v), ("name", s(name))]);
    let args = |args: &BTreeMap<String, Arg>| {
        let one = |(n, a): (&String, &Arg)| match a {
            Arg::Expr(e) => expr(n, e),
            Arg::Literal(v) => literal(n, v.clone()),
        };
        args.iter().map(one).collect::<Vec<_>>()
    };
    match kind {
        StepKind::Invoke { args: a, .. } => args(a),
        StepKind::Assign { var, expr: e } => vec![literal("var", s(var)), expr("expr", e)],
        StepKind::If { branches, .. } => {
            branches.iter().enumerate().map(|(i, b)| expr(&format!("branch{i}.cond"), &b.cond)).collect()
        }
        StepKind::Loop { mode, max_iterations, .. } => {
            let mut out = match mode {
                LoopMode::Counted { var, from, to, step } => {
                    vec![literal("var", s(var)), expr("from", from), expr("to", to), expr("step", step)]
                }
                LoopMode::While { cond } => vec![expr("cond", cond)],
            };
            out.push(literal("max_iterations", CValue::Num(f64::from(*max_iterations))));
            out
        }
        StepKind::Call { subroutine, args: a, .. } => {
            let mut out = vec![literal("subroutine", s(subroutine))];
            // An argument may be called `subroutine` too, so arguments keep their path here.
            out.extend(args(&a.iter().map(|(n, v)| (format!("args.{n}"), v.clone())).collect()));
            out
        }
        StepKind::Return { expr: e } => e.iter().map(|e| expr("expr", e)).collect(),
        StepKind::Label { name } => vec![literal("name", s(name))],
        StepKind::Jump { label, cond } => {
            std::iter::once(literal("label", s(label))).chain(cond.iter().map(|c| expr("cond", c))).collect()
        }
        StepKind::Operator { descriptor } => vec![literal("descriptor", CValue::Obj(descriptor.clone()))],
        StepKind::Comment { text } => {
            let text = Text { text: text.clone(), untrusted: true };
            vec![obj([("name", s("text")), ("text", text.to_value())])]
        }
    }
}

// ------------------------------------------------------------------ summary view

/// The summary view.
pub fn summary_view(program: &Program, facts: &Facts<'_>) -> Vec<Block> {
    let errors = facts.check.diagnostics.iter().filter(|d| d.severity == crate::flow::Severity::Error);
    let space = uuid_v5(&Uuid::from_bytes(*program.program_id.as_bytes()), b"summary-view");
    let mut b = Blocks { facts, space, errors: errors.filter_map(|d| d.step_id).collect(), out: Vec::new() };
    b.steps(&program.main, None);
    for (i, sub) in program.subroutines.iter().enumerate() {
        let title = fixed(format!("Subroutine {}", i.saturating_add(1)));
        let at = b.open(&format!("subroutine/{i}"), "subroutine", title, None);
        b.steps(&sub.body, Some(at));
    }
    b.out
}

struct Blocks<'a> {
    facts: &'a Facts<'a>,
    space: Uuid,
    errors: BTreeSet<Uuid7>,
    out: Vec<Block>,
}

/// The block being filled.
struct Current {
    at: usize,
    /// Domain and primary element of the last `invoke`.
    last: Option<(String, Option<Vec<u8>>)>,
    titles: Vec<String>,
}

fn fixed(text: String) -> Text {
    Text { text, untrusted: false }
}

impl Blocks<'_> {
    /// Opens a block and returns its place in `out`.
    fn open(&mut self, name: &str, kind: &'static str, title: Text, parent: Option<usize>) -> usize {
        self.out.push(Block {
            block_id: uuid_v5(&self.space, name.as_bytes()),
            parent: parent.and_then(|p| self.out.get(p)).map(|p| p.block_id),
            kind,
            title,
            step_ids: Vec::new(),
            has_errors: false,
            provenance: BTreeSet::new(),
        });
        self.out.len().saturating_sub(1)
    }

    fn put(&mut self, at: usize, id: Uuid7) {
        let (error, tag) = (self.errors.contains(&id), self.facts.unadopted.get(&id));
        if let Some(b) = self.out.get_mut(at) {
            b.step_ids.push(id);
            b.has_errors |= error;
            b.provenance.extend(tag.cloned());
        }
    }

    /// Adds what the blocks after `at` have to block `at`: they are all inside it.
    fn gather(&mut self, at: usize) {
        let after = at.saturating_add(1).min(self.out.len());
        let (head, tail) = self.out.split_at_mut(after);
        if let Some(b) = head.last_mut() {
            for t in tail {
                b.has_errors |= t.has_errors;
                b.provenance.extend(t.provenance.iter().cloned());
            }
        }
    }

    fn steps(&mut self, steps: &[Step], parent: Option<usize>) {
        let mut now: Option<Current> = None;
        for step in steps {
            let id = step.step_id;
            match &step.kind {
                StepKind::Comment { text } if text.starts_with("##") => {
                    self.close(now.take());
                    let title = Text { text: text.trim_start_matches('#').trim().to_owned(), untrusted: true };
                    let at = self.open(&format!("{id}/section"), "section", title, parent);
                    self.put(at, id);
                    now = Some(Current { at, last: None, titles: Vec::new() });
                }
                StepKind::Operator { .. } | StepKind::Loop { .. } | StepKind::If { .. } => {
                    self.close(now.take());
                    let kind = step.kind.as_str();
                    let title = fixed(kind_title(&step.kind).to_owned());
                    let at = self.open(&format!("{id}/{kind}"), kind, title, parent);
                    self.put(at, id);
                    match &step.kind {
                        StepKind::Loop { body, .. } => self.steps(body, Some(at)),
                        StepKind::If { branches, else_body } => {
                            branches.iter().for_each(|b| self.steps(&b.body, Some(at)));
                            self.steps(else_body, Some(at));
                        }
                        _ => {}
                    }
                }
                StepKind::Invoke { command, major, args, .. } => {
                    let def = def_of(self.facts.manifest, command, *major);
                    let domain = command.split('.').next().unwrap_or_default().to_owned();
                    let key = (domain, def.and_then(|d| primary(d, args)));
                    if now.as_ref().is_some_and(|c| c.last.as_ref().is_some_and(|l| *l != key)) {
                        self.close(now.take());
                    }
                    let c = self.current(&mut now, id, parent);
                    c.last = Some(key);
                    c.titles.push(def.map_or_else(|| "Unknown command".to_owned(), |d| d.title.clone()));
                    let at = c.at;
                    self.put(at, id);
                }
                _ => {
                    let at = self.current(&mut now, id, parent).at;
                    self.put(at, id);
                }
            }
        }
        self.close(now);
        if let Some(p) = parent {
            self.gather(p);
        }
    }

    fn current<'c>(&mut self, now: &'c mut Option<Current>, id: Uuid7, parent: Option<usize>) -> &'c mut Current {
        now.get_or_insert_with(|| {
            let title = fixed("Program steps".to_owned());
            let at = self.open(&format!("{id}/commands"), "commands", title, parent);
            Current { at, last: None, titles: Vec::new() }
        })
    }

    /// Titles a finished block of commands.
    fn close(&mut self, now: Option<Current>) {
        let Some(c) = now else { return };
        if let (Some(b), false) = (self.out.get_mut(c.at), c.titles.is_empty()) {
            if b.kind == "commands" {
                b.title = fixed(commands_title(&c.titles));
            }
        }
    }
}

/// `Fit plane`, `Fit plane (3 times)`, `Fit plane, Fit circle and 2 more`.
fn commands_title(titles: &[String]) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for t in titles {
        match counts.iter_mut().find(|(n, _)| n == t) {
            Some((_, n)) => *n = n.saturating_add(1),
            None => counts.push((t, 1)),
        }
    }
    let one = |(t, n): &(&str, usize)| if *n == 1 { (*t).to_owned() } else { format!("{t} ({n} times)") };
    let shown = counts.iter().take(2).map(one).collect::<Vec<_>>().join(", ");
    match counts.len().saturating_sub(2) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

/// The canonical form of the primary element argument (module docs).
fn primary(def: &CommandDef, args: &BTreeMap<String, Arg>) -> Option<Vec<u8>> {
    let CValue::Obj(schema) = &def.params_schema else { return None };
    let Some(CValue::Obj(props)) = schema.get("properties") else { return None };
    let marked = |p: &CValue| matches!(p, CValue::Obj(o) if o.get("x-ref") == Some(&s("element")));
    let name = props.iter().find(|(_, p)| marked(p)).map(|(n, _)| n.as_str());
    match args.get(name.unwrap_or("element"))? {
        Arg::Expr(e) => Some(e.clone().into_bytes()),
        Arg::Literal(v) => to_canonical_bytes(v).ok(),
    }
}

// ------------------------------------------------------------------ pages

/// One page of a view of `len` items: where it starts and ends, and the cursor of the next page if
/// there is one. A cursor is
/// `<state>.<offset>`, where `state` names what the view was computed from; a cursor of another
/// state, or past the end, is `None`.
pub fn page(len: usize, state: &str, cursor: Option<&str>) -> Option<(usize, usize, Option<String>)> {
    let start = match cursor {
        None => 0,
        Some(c) => {
            let (of, offset) = c.rsplit_once('.')?;
            let start = super::number(offset).filter(|n| *n > 0 && *n < len)?;
            (of == state).then_some(start)?
        }
    };
    let end = len.min(start.saturating_add(PAGE));
    let next = (end < len).then(|| format!("{state}.{end}"));
    Some((start, end, next))
}
