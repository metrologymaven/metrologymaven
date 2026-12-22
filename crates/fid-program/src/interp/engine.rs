//! The execution engine (spec node `AUTO.PROG.INTERP.ENGINE`).
//!
//! [`Interpreter::start`] checks a program and its binding and returns a [`RunHandle`];
//! [`RunHandle::run`] walks `AUTO.PROG.FLOW`'s control-flow graph with an explicit frame stack
//! until the run ends or has to wait. There is no thread and no clock here: when a hook holds
//! the run or an operator step waits, `run` returns, and the host calls it again after
//! [`RunHandle::release`] or [`RunHandle::submit_operator_input`]. The same program, binding,
//! answers and command results therefore give the same invocations, byte for byte (REQ-002).
//!
//! The rules pinned here, where the format and `AUTO.PROG.FLOW` leave them to the run:
//!
//! - **Counted loops.** `from`, `to` and `step` are evaluated once, when the loop is entered.
//!   The body runs for `from`, `from + step`, ... up to and including `to` (down to it for a
//!   negative step). A step of 0 stops the run with `bad_loop_step`.
//! - **Limits.** A loop's condition is tested first; if it holds and `max_iterations` bodies have
//!   run, the run stops with `iteration_limit` at the loop step (REQ-003). A call that would be
//!   nested deeper than 64 stops it with `depth_limit` at the call step (REQ-004).
//! - **Step key.** [`StepKey`] is the step ID and a path that makes every dynamic execution of a
//!   step in one run distinct: the 1-based iteration number of each enclosing loop, outermost
//!   first, and, inside a subroutine, the caller's path at the call and the 1-based number of the
//!   call among all calls of the run before the subroutine's own loops. Idempotency keys derive
//!   from it, so two calls of one subroutine never share a key.
//! - **Variables.** Scoping is that of `AUTO.PROG.EXPR.TYPES`: a block's names end with the
//!   block, each loop iteration has a fresh block, and a subroutine sees the globals and its own
//!   parameters. A name that is declared but not yet assigned (a program variable, an optional
//!   parameter without a value, a binding a jump skipped) stops the run with `unbound_variable`
//!   when an expression reads it.
//! - **Values.** Every expression value is `not_of_record` (REQ-007): the type has no other
//!   state. A bound result additionally names its fields that the manifest marks as values of
//!   record ([`Variable::of_record`]), for display and inspection. The engine writes no
//!   ResultRecord.
//!
//! **Events.** `started` and `finished` for every step: a call finishes when it returns, and a
//! loop is one step that starts when it is entered and finishes when its condition ends it (a
//! loop left by a jump or a return has no `finished`). Between them `waiting_operator`, `held`, then exactly one last event: `stopped` when the run stopped or
//! failed, else `ended`. The engine journals nothing itself.
//!
//! **Ends.** [`RunEnd::Stopped`] is a rule of the program or the host (a limit, a hook, a filed
//! request); [`RunEnd::Failed`] is a step that could not run (an evaluation error, a refused or
//! failed command, a call whose fate is unknown).

use super::call::{self, obj, perform, prepare, ArgValue, Invocation, RunScope, StepBus, StepOutcome, Stop};
use super::links::{Elements, Link};
use super::value::{read, BadValue};
use crate::check::{check_program, CheckResult};
use crate::expr::eval::{eval_expr, Env, Value, V};
use crate::expr::syntax::{parse_expr, Expr, ExprKind};
use crate::expr::types::infer::Kinds;
use crate::expr::types::{check_types, parse_type, schema_type, Kind, Type};
use crate::family::{Binding, BindingError, Family, ParamType};
use crate::flow::{analyse_flow, call_stop, iteration_stop, EdgeKind, SubId, Target};
use crate::fmt::{Arg, LoopMode, Program, Step, StepKind, Uuid7};
use crate::oper::OperatorDescriptor;
use fid_bus::handler::CancelToken;
use fid_canon::CValue;
use fid_registry::{CommandDef, CommandRef, Manifest, QuantityCatalogue};
use fid_types::{CommandId, Digest, SideEffect};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

/// The quantity catalogue a run holds.
pub type SharedCatalogue = Arc<dyn QuantityCatalogue + Send + Sync>;

/// The stop code of a read of an unassigned name.
pub const UNBOUND_VARIABLE: &str = "unbound_variable";
/// The stop code of a step that names an element whose link gives nothing ([`super::links`]).
pub const ELEMENT_UNRESOLVED: &str = "element_unresolved";
/// The stop code of a counted loop with step 0.
pub const BAD_LOOP_STEP: &str = "bad_loop_step";
/// The stop code of a broken engine invariant (never expected for a checked program).
pub const INTERPRETER_ERROR: &str = "interpreter_error";

// ------------------------------------------------------------------ hooks

/// One dynamic execution of a step (module docs).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StepKey {
    /// The step's ID in the program.
    pub step_id: Uuid7,
    /// Iteration counts of the enclosing loops, outermost first; empty outside any loop. Inside a
    /// subroutine it starts with the caller's path and the call's number.
    pub iteration_path: Vec<u32>,
}

impl StepKey {
    /// A step of `main` outside any loop.
    pub fn top(step_id: Uuid7) -> StepKey {
        StepKey { step_id, iteration_path: Vec::new() }
    }

    /// `{"iteration_path", "step_id"}`.
    pub fn to_value(&self) -> CValue {
        obj([
            ("iteration_path", CValue::Arr(self.iteration_path.iter().map(|n| CValue::Num(f64::from(*n))).collect())),
            ("step_id", CValue::Str(self.step_id.to_string())),
        ])
    }
}

/// What a step about to run will do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepInfo {
    /// The command an `invoke` step issues (`None` for an operator step).
    pub command: Option<CommandId>,
    /// The command's side-effect class, from the manifest (`None` for an operator step).
    pub class: Option<SideEffect>,
}

/// A hook's answer at a step boundary.
#[derive(Debug, Clone, PartialEq)]
pub enum HookDecision {
    Allow,
    /// Stop the run before the step.
    Stop(Stop),
    /// Wait at the step, for this display-safe reason, until the host releases or cancels.
    Hold(String),
}

/// A pre- and post-step hook (REQ-005, REQ-006). Hooks run in registration order; the first
/// `Stop` or `Hold` decides. [`RunHandle::release`] passes the hook that held, for that step.
pub trait StepHook {
    /// Called before every `invoke` and `operator` step.
    fn before_step(&mut self, key: &StepKey, info: &StepInfo) -> HookDecision;
    /// Called after every `invoke` step that ran.
    fn after_step(&mut self, _key: &StepKey, _result: &CValue) {}
}

// ------------------------------------------------------------------ events and ends

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunEnd {
    Completed,
    Stopped(String, StepKey),
    Cancelled,
    Failed(String, StepKey),
}

impl RunEnd {
    /// `completed`, `stopped`, `cancelled` or `failed`.
    pub fn as_str(&self) -> &'static str {
        match self {
            RunEnd::Completed => "completed",
            RunEnd::Stopped(..) => "stopped",
            RunEnd::Cancelled => "cancelled",
            RunEnd::Failed(..) => "failed",
        }
    }

    /// The stop code and step of a stopped or failed run.
    pub fn stop(&self) -> Option<(&str, &StepKey)> {
        match self {
            RunEnd::Stopped(c, k) | RunEnd::Failed(c, k) => Some((c, k)),
            RunEnd::Completed | RunEnd::Cancelled => None,
        }
    }
}

/// What happened (module docs).
#[derive(Debug, Clone, PartialEq)]
pub enum RunEventKind {
    Started,
    Finished,
    /// The step's descriptor, as the program holds it.
    WaitingOperator {
        descriptor: CValue,
    },
    Held {
        reason: String,
    },
    Stopped {
        code: String,
        detail: CValue,
    },
    Ended,
}

impl RunEventKind {
    /// Stable name.
    pub fn as_str(&self) -> &'static str {
        match self {
            RunEventKind::Started => "started",
            RunEventKind::Finished => "finished",
            RunEventKind::WaitingOperator { .. } => "waiting_operator",
            RunEventKind::Held { .. } => "held",
            RunEventKind::Stopped { .. } => "stopped",
            RunEventKind::Ended => "ended",
        }
    }
}

/// One event of a run.
#[derive(Debug, Clone, PartialEq)]
pub struct RunEvent {
    pub run_id: Uuid7,
    pub step: Option<StepKey>,
    pub kind: RunEventKind,
}

// ------------------------------------------------------------------ start

/// What a run is started with.
pub struct RunArgs<'a> {
    /// The program's canonical bytes.
    pub program: &'a [u8],
    pub manifest: &'a Manifest,
    pub manifest_digest: Digest,
    pub catalogue: SharedCatalogue,
    pub binding: &'a Binding,
    pub scope: RunScope,
    pub hooks: Vec<Box<dyn StepHook>>,
    pub cancel: CancelToken,
    /// For an exact replay: the journaled answer of every operator step. `None` for a live run.
    pub recorded_inputs: Option<BTreeMap<StepKey, CValue>>,
}

/// Why a run did not start. Nothing was executed.
#[derive(Debug, Clone, PartialEq)]
pub enum StartError {
    /// `program_check_failed` (REQ-001).
    CheckFailed(Box<CheckResult>),
    /// `binding_invalid`: every error of the binding.
    BindingInvalid(Vec<BindingError>),
    /// `interpreter_error`: the checked program could not be prepared (never expected).
    Internal(&'static str),
}

impl StartError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            StartError::CheckFailed(_) => "program_check_failed",
            StartError::BindingInvalid(_) => "binding_invalid",
            StartError::Internal(_) => INTERPRETER_ERROR,
        }
    }
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StartError::CheckFailed(r) => {
                write!(f, "program_check_failed")?;
                r.diagnostics.iter().take(8).try_for_each(|d| write!(f, "; {}", d.message))
            }
            StartError::BindingInvalid(e) => {
                write!(f, "binding_invalid")?;
                e.iter().take(8).try_for_each(|e| write!(f, "; {} {}", e.code(), e.param().unwrap_or("")))
            }
            StartError::Internal(e) => write!(f, "{INTERPRETER_ERROR}: {e}"),
        }
    }
}

impl std::error::Error for StartError {}

/// The engine's entry point.
#[derive(Debug, Clone, Copy)]
pub struct Interpreter;

/// An expression with the names it reads.
#[derive(Debug, Clone)]
struct Parsed {
    expr: Expr,
    names: BTreeSet<String>,
}

/// The result binding of an `invoke`.
#[derive(Debug, Clone)]
struct ResultShape {
    ty: Type,
    of_record: BTreeSet<String>,
}

/// Enclosing bodies, outermost first: the container step and the body index.
type BodyPath = Vec<(Uuid7, usize)>;

#[derive(Debug, Clone)]
struct Node {
    kind: StepKind,
    /// Where the step is in its unit.
    path: BodyPath,
    edges: Vec<(Target, EdgeKind)>,
    def: Option<Arc<CommandDef>>,
    result: Option<ResultShape>,
    exprs: BTreeMap<String, Parsed>,
}

#[derive(Debug, Clone)]
struct UnitInfo {
    entry: Target,
    params: Vec<(String, Type)>,
    returns: Option<Type>,
}

/// The prepared program, shared by the steps of a run.
struct Plan {
    nodes: BTreeMap<Uuid7, Node>,
    /// `main` first, then each subroutine by index.
    units: Vec<UnitInfo>,
    /// Subroutine name to its index in `units` (the first of a name binds).
    names: BTreeMap<String, usize>,
    /// The declared program variables.
    variables: BTreeMap<String, Type>,
    /// Which elements the program works on ([`super::links`]).
    elements: Elements,
    links: BTreeMap<Uuid7, Vec<(String, Link)>>,
    kinds: Kinds,
    cat: SharedCatalogue,
    digest: Digest,
}

fn names_of(e: &Expr) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut stack = vec![e];
    while let Some(e) = stack.pop() {
        match &e.kind {
            ExprKind::Ident(n) => {
                out.insert(n.as_str().to_string());
            }
            ExprKind::Field(b, _) | ExprKind::Unary(_, b) => stack.push(b),
            ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) => stack.extend([&**a, &**b]),
            ExprKind::Cond(a, b, c) => stack.extend([&**a, &**b, &**c]),
            ExprKind::Call(_, xs) => stack.extend(xs),
            ExprKind::Int(_) | ExprKind::Dec(_) | ExprKind::Qty(..) | ExprKind::Str(_) | ExprKind::Bool(_) => {}
        }
    }
    out
}

/// The expression sources of a step by slot, named as the type checker names them.
fn sources(kind: &StepKind) -> Vec<(String, &str)> {
    match kind {
        StepKind::Invoke { args, .. } | StepKind::Call { args, .. } => args
            .iter()
            .filter_map(|(n, a)| match a {
                Arg::Expr(e) => Some((format!("args.{n}"), e.as_str())),
                Arg::Literal(_) => None,
            })
            .collect(),
        StepKind::Assign { expr, .. } | StepKind::Return { expr: Some(expr) } => vec![("expr".into(), expr)],
        StepKind::If { branches, .. } => {
            branches.iter().enumerate().map(|(i, b)| (format!("branches.{i}.cond"), b.cond.as_str())).collect()
        }
        StepKind::Loop { mode: LoopMode::Counted { from, to, step, .. }, .. } => {
            vec![("from".into(), from), ("to".into(), to), ("step".into(), step)]
        }
        StepKind::Loop { mode: LoopMode::While { cond }, .. } | StepKind::Jump { cond: Some(cond), .. } => {
            vec![("cond".into(), cond)]
        }
        StepKind::Return { expr: None }
        | StepKind::Jump { cond: None, .. }
        | StepKind::Label { .. }
        | StepKind::Operator { .. }
        | StepKind::Comment { .. } => Vec::new(),
    }
}

/// Every step of a unit with its path of enclosing bodies.
fn walk(body: &[Step]) -> Vec<(&Step, BodyPath)> {
    let mut out = Vec::new();
    let mut stack: Vec<(&[Step], BodyPath)> = vec![(body, Vec::new())];
    while let Some((steps, path)) = stack.pop() {
        for s in steps {
            let mut inner = |body, i| {
                let mut p = path.clone();
                p.push((s.step_id, i));
                stack.push((body, p));
            };
            match &s.kind {
                StepKind::If { branches, else_body } => {
                    for (i, b) in branches.iter().enumerate() {
                        inner(&b.body, i);
                    }
                    inner(else_body, branches.len());
                }
                StepKind::Loop { body, .. } => inner(body, 0),
                _ => {}
            }
            out.push((s, path.clone()));
        }
    }
    out
}

fn param_type(ty: ParamType, kind: Option<&str>) -> Option<Type> {
    Some(match ty {
        ParamType::Boolean => Type::Bool,
        ParamType::Integer => Type::Int,
        ParamType::Number => Type::Decimal,
        ParamType::String => Type::Str,
        ParamType::Quantity => Type::Quantity(Kind::Named(kind?.to_string())),
        ParamType::Ref(e) => Type::Element(e.as_str().to_string()),
        ParamType::DataHandle => Type::Element("data_handle".into()),
    })
}

impl Plan {
    fn build(program: &Program, manifest: &Manifest, cat: SharedCatalogue) -> Result<Plan, &'static str> {
        let kinds = Kinds::new(cat.as_ref()).map_err(|_| "the catalogue gives one unit two kinds")?;
        let types = check_types(program, manifest, cat.as_ref());
        let flow = analyse_flow(program, &types);
        let ty = |src: &str| parse_type(src, &kinds, manifest, 0).ok_or("a declared type does not parse");
        let mut units = vec![UnitInfo { entry: Target::Exit, params: Vec::new(), returns: None }];
        let mut names = BTreeMap::new();
        for (i, s) in program.subroutines.iter().enumerate() {
            let params =
                s.params.iter().map(|p| Ok((p.name.clone(), ty(&p.ty)?))).collect::<Result<_, &'static str>>()?;
            let returns = s.returns.as_deref().map(ty).transpose()?;
            units.push(UnitInfo { entry: Target::Exit, params, returns });
            names.entry(s.name.clone()).or_insert(i.saturating_add(1));
        }
        let variables =
            program.variables.iter().map(|v| Ok((v.name.clone(), ty(&v.ty)?))).collect::<Result<_, &'static str>>()?;
        let mut edges: BTreeMap<Uuid7, Vec<(Target, EdgeKind)>> = BTreeMap::new();
        for (id, cfg) in &flow.cfgs {
            if let Some(u) = units.get_mut(unit_index(*id)) {
                u.entry = cfg.entry;
            }
            for e in &cfg.edges {
                edges.entry(e.from).or_default().push((e.to, e.kind));
            }
        }
        let mut nodes = BTreeMap::new();
        let bodies = std::iter::once(&program.main).chain(program.subroutines.iter().map(|s| &s.body));
        for (step, path) in bodies.flat_map(|b| walk(b)) {
            let mut exprs = BTreeMap::new();
            for (slot, src) in sources(&step.kind) {
                let expr = parse_expr(src).map_err(|_| "an expression does not parse")?;
                exprs.insert(slot, Parsed { names: names_of(&expr), expr });
            }
            let (mut def, mut result) = (None, None);
            if let StepKind::Invoke { command, major, bind, .. } = &step.kind {
                let d = manifest
                    .commands
                    .get(&CommandRef { id: command.clone(), major: *major })
                    .ok_or("a command is not in the manifest")?;
                if bind.is_some() {
                    let ty = schema_type(&d.result_schema, &format!("{command}@{major}"), &kinds, 0)
                        .ok_or("a bound result has no static type")?;
                    result = Some(ResultShape { ty, of_record: call::of_record_fields(&d.result_schema) });
                }
                def = Some(Arc::new(d.clone()));
            }
            let edges = edges.remove(&step.step_id).unwrap_or_default();
            nodes.insert(step.step_id, Node { kind: step.kind.clone(), path, edges, def, result, exprs });
        }
        let digest = program.digest().map_err(|_| "the program has no digest")?;
        let elements = Elements::read(&program.meta)?;
        let links = elements.by_step();
        Ok(Plan { nodes, units, names, variables, elements, links, kinds, cat, digest })
    }
}

fn unit_index(s: SubId) -> usize {
    match s {
        SubId::Main => 0,
        SubId::Sub(i) => i.saturating_add(1),
    }
}

impl Interpreter {
    /// Checks `args` and prepares a run paused before its first step (REQ-001). Nothing is
    /// executed.
    pub fn start(args: RunArgs<'_>) -> Result<RunHandle, StartError> {
        let cat = args.catalogue;
        let checked = check_program(args.program, args.manifest, args.manifest_digest, cat.as_ref());
        if !checked.passed {
            return Err(StartError::CheckFailed(Box::new(checked)));
        }
        let program = Program::parse(args.program).map_err(|_| StartError::Internal("the program does not parse"))?;
        let family = Family::from_program(&program, cat.as_ref()).map_err(StartError::BindingInvalid)?;
        let errors = family.check(args.binding, cat.as_ref());
        if !errors.is_empty() {
            return Err(StartError::BindingInvalid(errors));
        }
        let plan = Plan::build(&program, args.manifest, cat).map_err(StartError::Internal)?;
        let mut globals = Scope::new();
        for p in family.params() {
            let ty =
                param_type(p.ty, p.quantity_kind.as_deref()).ok_or(StartError::Internal("a parameter has no type"))?;
            let value = match args.binding.get(&p.name).or(p.default.as_ref()) {
                None => None,
                Some(v) => Some(
                    read(&v.to_value(), &ty, None, &plan.kinds, plan.cat.as_ref(), 0)
                        .map_err(|_| StartError::Internal("a checked binding value does not convert"))?,
                ),
            };
            globals.insert(p.name.clone(), Variable::new(ty, value));
        }
        for (name, ty) in &plan.variables {
            globals.insert(name.clone(), Variable::new(ty.clone(), None));
        }
        let entry = plan.units.first().map_or(Target::Exit, |u| u.entry);
        Ok(RunHandle {
            frames: vec![Frame::new(0, entry, Vec::new(), None)],
            plan: Arc::new(plan),
            scope: args.scope,
            hooks: args.hooks,
            cancel: args.cancel,
            recorded: args.recorded_inputs,
            globals,
            linked: BTreeMap::new(),
            calls: 0,
            executed: BTreeSet::new(),
            phase: Phase::Ready,
        })
    }
}

// ------------------------------------------------------------------ run state

/// A variable of the run: its declared type, its value once assigned, and what is known of the
/// value's origin.
#[derive(Debug, Clone, PartialEq)]
pub struct Variable {
    ty: Type,
    value: Option<Value>,
    of_record: BTreeSet<String>,
    untrusted: bool,
}

impl Variable {
    fn new(ty: Type, value: Option<Value>) -> Variable {
        Variable { ty, value, of_record: BTreeSet::new(), untrusted: false }
    }

    pub fn ty(&self) -> &Type {
        &self.ty
    }

    /// The value, `None` while the name is declared but not assigned.
    pub fn value(&self) -> Option<&Value> {
        self.value.as_ref()
    }

    /// The fields of a bound command result that the manifest marks as values of record. Every
    /// other field, and every value an expression computes, is not of record.
    pub fn of_record(&self) -> &BTreeSet<String> {
        &self.of_record
    }

    /// Whether the value is text an operator typed (C6). The mark is that of the variable; an
    /// expression over it yields an unmarked value.
    pub fn untrusted(&self) -> bool {
        self.untrusted
    }
}

type Scope = BTreeMap<String, Variable>;

#[derive(Debug, Clone)]
struct LoopRun {
    /// Bodies started so far.
    count: u32,
    /// A counted loop's next value, bound and step.
    counted: Option<(i64, i64, i64)>,
}

/// Where a returning subroutine goes back to.
#[derive(Debug, Clone)]
struct CallSite {
    key: StepKey,
    step: Uuid7,
    bind: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct Frame {
    unit: usize,
    at: Target,
    /// The open blocks: the unit's own (`None`), then one per enclosing body of the current step.
    blocks: Vec<(Option<(Uuid7, usize)>, Scope)>,
    loops: BTreeMap<Uuid7, LoopRun>,
    /// The path every step of this frame starts with (module docs).
    base: Vec<u32>,
    site: Option<CallSite>,
}

impl Frame {
    fn new(unit: usize, at: Target, base: Vec<u32>, site: Option<CallSite>) -> Frame {
        Frame { unit, at, blocks: vec![(None, Scope::new())], loops: BTreeMap::new(), base, site }
    }
}

/// Where the run stands between two calls of [`RunHandle::run`].
#[derive(Debug, Clone)]
pub(super) enum Phase {
    /// The next step may start.
    Ready,
    /// The hook at this index held the step.
    Held {
        key: StepKey,
        reason: String,
        hook: usize,
    },
    /// The hooks before this index have passed the step.
    Released {
        key: StepKey,
        hook: usize,
    },
    /// An operator step waits for its answer.
    Waiting {
        key: StepKey,
        descriptor: Box<OperatorDescriptor>,
    },
    /// The answer is journaled and bound; the step finishes next.
    Answered {
        key: StepKey,
    },
    Ended(RunEnd),
}

/// What [`RunHandle::run`] and [`RunHandle::step`] return.
#[derive(Debug, Clone, PartialEq)]
pub enum RunState {
    /// The next step may start (only [`RunHandle::step`] returns it).
    Ready,
    /// A hook holds the step; see [`RunHandle::release`].
    Held {
        key: StepKey,
        reason: String,
    },
    /// The step waits for an operator; see [`RunHandle::submit_operator_input`].
    Waiting {
        key: StepKey,
    },
    Ended(RunEnd),
}

/// What a run reaches while it executes.
pub struct Ports<'a> {
    pub bus: &'a mut dyn StepBus,
    pub events: &'a mut dyn FnMut(&RunEvent),
}

/// A prepared or running program (module docs).
pub struct RunHandle {
    plan: Arc<Plan>,
    pub(super) scope: RunScope,
    hooks: Vec<Box<dyn StepHook>>,
    cancel: CancelToken,
    pub(super) recorded: Option<BTreeMap<StepKey, CValue>>,
    pub(super) globals: Scope,
    pub(super) frames: Vec<Frame>,
    /// What each recorded element ID is in this run, once its step has run.
    linked: BTreeMap<String, String>,
    /// Calls made so far in the run.
    calls: u32,
    executed: BTreeSet<StepKey>,
    pub(super) phase: Phase,
}

impl fmt::Debug for RunHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RunHandle").field("scope", &self.scope).field("phase", &self.phase).finish_non_exhaustive()
    }
}

/// How a step ended the run.
enum Halt {
    /// [`RunEnd::Stopped`].
    Stop(Stop),
    /// [`RunEnd::Failed`].
    Fail(Stop),
}

fn fail(s: Stop) -> Halt {
    Halt::Fail(s)
}

fn broken(what: &str) -> Halt {
    Halt::Fail(Stop::new(INTERPRETER_ERROR, what))
}

impl RunHandle {
    pub fn run_scope(&self) -> &RunScope {
        &self.scope
    }

    /// The digest of the program the run executes.
    pub fn program_digest(&self) -> Digest {
        self.plan.digest
    }

    /// Every step that ran, by key.
    pub fn executed(&self) -> &BTreeSet<StepKey> {
        &self.executed
    }

    /// Where the run stands.
    pub fn state(&self) -> RunState {
        match &self.phase {
            Phase::Ready | Phase::Released { .. } | Phase::Answered { .. } => RunState::Ready,
            Phase::Held { key, reason, .. } => RunState::Held { key: key.clone(), reason: reason.clone() },
            Phase::Waiting { key, .. } => RunState::Waiting { key: key.clone() },
            Phase::Ended(e) => RunState::Ended(e.clone()),
        }
    }

    /// The key of the step that runs next, `None` when the run ended (or `main` is empty).
    pub fn next_key(&self) -> Option<StepKey> {
        match (&self.phase, self.frames.last()) {
            (Phase::Ended(_), _) | (_, None) => None,
            (_, Some(f)) => match f.at {
                Target::Step(id) => self.key_in(f, id),
                Target::Exit | Target::Entry(_) => None,
            },
        }
    }

    /// The call stack, innermost first: the subroutine's index (`None` for `main`) and the call
    /// step that entered it.
    pub fn call_stack(&self) -> Vec<(Option<usize>, Option<StepKey>)> {
        self.frames.iter().rev().map(|f| (f.unit.checked_sub(1), f.site.as_ref().map(|s| s.key.clone()))).collect()
    }

    /// Every name in scope at the current step, innermost declaration first in effect.
    pub fn variables(&self) -> BTreeMap<String, &Variable> {
        let mut out: BTreeMap<String, &Variable> = self.globals.iter().map(|(k, v)| (k.clone(), v)).collect();
        for (_, s) in self.frames.last().map(|f| f.blocks.as_slice()).unwrap_or_default() {
            out.extend(s.iter().map(|(k, v)| (k.clone(), v)));
        }
        out
    }

    /// The variable `name` in scope at the current step.
    pub fn variable(&self, name: &str) -> Option<&Variable> {
        let local = self.frames.last().and_then(|f| f.blocks.iter().rev().find_map(|(_, s)| s.get(name)));
        local.or_else(|| self.globals.get(name))
    }

    fn variable_mut(&mut self, name: &str) -> Option<&mut Variable> {
        let local = self.frames.last_mut().and_then(|f| f.blocks.iter_mut().rev().find_map(|(_, s)| s.get_mut(name)));
        match local {
            Some(v) => Some(v),
            None => self.globals.get_mut(name),
        }
    }

    pub(super) fn cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Passes the hook that holds the run, for this step only; the hooks after it still decide.
    /// `false` when no hook holds it.
    pub fn release(&mut self) -> bool {
        if let Phase::Held { key, hook, .. } = &self.phase {
            self.phase = Phase::Released { key: key.clone(), hook: hook.saturating_add(1) };
            return true;
        }
        false
    }

    /// Stops the run where a hook holds it or an operator step waits (a host that decides that
    /// itself). `false`, and nothing stopped, when it is at neither.
    pub fn stop_waiting(&mut self, stop: Stop, events: &mut dyn FnMut(&RunEvent)) -> bool {
        let (Phase::Held { key, .. } | Phase::Waiting { key, .. }) = &self.phase else { return false };
        let key = key.clone();
        self.halt(Halt::Stop(stop), &key, events);
        true
    }

    /// Runs until the run ends, a hook holds it or an operator step waits.
    pub fn run(&mut self, ports: &mut Ports<'_>) -> RunState {
        loop {
            match self.step(ports) {
                RunState::Ready => {}
                other => return other,
            }
        }
    }

    /// Executes at most one step. A cancelled run starts no step, whatever it was doing
    /// (REQ-008).
    pub fn step(&mut self, ports: &mut Ports<'_>) -> RunState {
        if let Phase::Answered { key } = &self.phase {
            // The answer is journaled: the step finished, even if the run was cancelled since.
            let key = key.clone();
            self.phase = Phase::Ready;
            self.finished(&key, ports.events);
            if let Err(h) = self.advance(key.step_id) {
                self.halt(h, &key, ports.events);
            }
            if !matches!(self.phase, Phase::Ended(_)) {
                self.settle(ports.events);
            }
            return self.state();
        }
        if matches!(self.phase, Phase::Ended(_)) {
            return self.state();
        }
        if self.cancelled() {
            self.end(RunEnd::Cancelled, ports.events);
            return self.state();
        }
        if matches!(self.phase, Phase::Held { .. } | Phase::Waiting { .. }) {
            return self.state();
        }
        self.settle(ports.events);
        let Some(key) = self.next_key().filter(|_| !matches!(self.phase, Phase::Ended(_))) else {
            return self.state();
        };
        if let Err(h) = self.execute(&key, ports) {
            self.halt(h, &key, ports.events);
        } else if !matches!(self.phase, Phase::Ended(_)) {
            self.settle(ports.events);
        }
        self.state()
    }

    /// Leaves every subroutine whose end was reached without a `return`, and ends the run at the
    /// end of `main`.
    fn settle(&mut self, events: &mut dyn FnMut(&RunEvent)) {
        while self.frames.last().is_some_and(|f| !matches!(f.at, Target::Step(_))) {
            if self.frames.len() <= 1 {
                self.end(RunEnd::Completed, events);
                return;
            }
            let key = self.frames.last().and_then(|f| f.site.as_ref()).map(|s| s.key.clone());
            if let (Err(h), Some(key)) = (self.leave(None, events), key) {
                self.halt(h, &key, events);
                return;
            }
        }
    }

    // -------------------------------------------------------------- events

    pub(super) fn emit(&self, kind: RunEventKind, step: Option<StepKey>, events: &mut dyn FnMut(&RunEvent)) {
        events(&RunEvent { run_id: self.scope.run_id, step, kind });
    }

    fn finished(&mut self, key: &StepKey, events: &mut dyn FnMut(&RunEvent)) {
        self.executed.insert(key.clone());
        self.emit(RunEventKind::Finished, Some(key.clone()), events);
    }

    fn end(&mut self, end: RunEnd, events: &mut dyn FnMut(&RunEvent)) {
        self.phase = Phase::Ended(end);
        self.emit(RunEventKind::Ended, None, events);
    }

    fn halt(&mut self, h: Halt, key: &StepKey, events: &mut dyn FnMut(&RunEvent)) {
        let (stop, end) = match h {
            Halt::Stop(s) => (s.clone(), RunEnd::Stopped(s.code, key.clone())),
            Halt::Fail(s) => (s.clone(), RunEnd::Failed(s.code, key.clone())),
        };
        self.phase = Phase::Ended(end);
        self.emit(RunEventKind::Stopped { code: stop.code, detail: stop.detail }, Some(key.clone()), events);
    }

    pub(super) fn descriptor_document(&self) -> CValue {
        match self.next_key().and_then(|k| self.plan.nodes.get(&k.step_id)).map(|n| &n.kind) {
            Some(StepKind::Operator { descriptor }) => CValue::Obj(descriptor.clone()),
            _ => CValue::Null,
        }
    }

    // -------------------------------------------------------------- moving

    fn key_in(&self, f: &Frame, id: Uuid7) -> Option<StepKey> {
        let node = self.plan.nodes.get(&id)?;
        let mut path = f.base.clone();
        path.extend(node.path.iter().filter_map(|(c, _)| f.loops.get(c)).map(|l| l.count));
        Some(StepKey { step_id: id, iteration_path: path })
    }

    /// The edge a step without a decision takes: every kind but a call's or a jump's own edge.
    fn fall_through(&self, id: Uuid7) -> Option<(Target, EdgeKind)> {
        self.plan.nodes.get(&id)?.edges.iter().rfind(|(_, k)| !matches!(k, EdgeKind::Call | EdgeKind::Jump)).copied()
    }

    /// Moves the current frame along `from`'s plain edge.
    fn advance(&mut self, from: Uuid7) -> Result<(), Halt> {
        let (to, _) = self.fall_through(from).ok_or_else(|| broken("a step has no successor"))?;
        self.goto(from, to)
    }

    /// Moves the current frame to `to`: blocks the target is not in are closed, new ones opened,
    /// and a loop is entered afresh unless control comes from inside it (or it has no body).
    fn goto(&mut self, from: Uuid7, to: Target) -> Result<(), Halt> {
        let plan = Arc::clone(&self.plan);
        let f = self.frames.last_mut().ok_or_else(|| broken("no frame"))?;
        f.at = to;
        let Target::Step(id) = to else { return Ok(()) };
        let node = plan.nodes.get(&id).ok_or_else(|| broken("an edge leads to no step"))?;
        let inside =
            from == id || plan.nodes.get(&from).is_some_and(|n| n.path.iter().any(|(container, _)| *container == id));
        f.loops.retain(|l, _| (*l == id && inside) || node.path.iter().any(|(c, _)| c == l));
        let open = f.blocks.iter().skip(1).zip(&node.path).take_while(|((b, _), p)| b.as_ref() == Some(*p)).count();
        f.blocks.truncate(open.saturating_add(1));
        f.blocks.extend(node.path.iter().skip(open).map(|p| (Some(*p), Scope::new())));
        Ok(())
    }

    /// Returns from the innermost subroutine with `value` and finishes its call step.
    fn leave(&mut self, value: Option<Value>, events: &mut dyn FnMut(&RunEvent)) -> Result<(), Halt> {
        let frame = self.frames.pop().ok_or_else(|| broken("no frame"))?;
        let site = frame.site.ok_or_else(|| broken("main has no caller"))?;
        self.finished(&site.key, events);
        // A binding belongs to the call step's block, so it is declared before control moves on.
        if let Some(name) = site.bind {
            let returns = self.plan.units.get(frame.unit).and_then(|u| u.returns.clone());
            let (Some(ty), Some(v)) = (returns, value) else { return Err(broken("a bound call returned nothing")) };
            self.declare(&name, Variable::new(ty, Some(v)))?;
        }
        self.advance(site.step)
    }

    // -------------------------------------------------------------- variables

    fn declare(&mut self, name: &str, v: Variable) -> Result<(), Halt> {
        let block = self.frames.last_mut().and_then(|f| f.blocks.last_mut()).ok_or_else(|| broken("no block"))?;
        block.1.insert(name.to_string(), v);
        Ok(())
    }

    pub(super) fn set_variable(&mut self, name: &str, value: Value, untrusted: bool) -> Result<(), Stop> {
        let Some(ty) = self.variable(name).map(|v| v.ty.clone()) else {
            return Err(Stop::new(UNBOUND_VARIABLE, name));
        };
        let value = coerce(value, &ty);
        // The same test the type checker makes statically, on the value itself.
        Env::new()
            .bind(name, ty, value.clone(), self.plan.cat.as_ref())
            .map_err(|e| Stop { code: e.code().to_string(), detail: e.to_value() })?;
        if let Some(v) = self.variable_mut(name) {
            v.value = Some(value);
            v.of_record = BTreeSet::new();
            v.untrusted = untrusted;
        }
        Ok(())
    }

    fn eval(&self, node: &Node, slot: &str) -> Result<Value, Halt> {
        let p = node.exprs.get(slot).ok_or_else(|| broken("an expression is missing"))?;
        let mut env = Env::new();
        for name in &p.names {
            let unbound = || fail(Stop { code: UNBOUND_VARIABLE.into(), detail: obj([("name", text(name))]) });
            let var = self.variable(name).ok_or_else(unbound)?;
            let value = var.value.clone().ok_or_else(unbound)?;
            env.set_checked(name, var.ty.clone(), value, self.plan.cat.digest());
        }
        eval_expr(&p.expr, &env, self.plan.cat.as_ref())
            .map_err(|e| fail(Stop { code: e.code().to_string(), detail: e.to_value() }))
    }

    fn eval_bool(&self, node: &Node, slot: &str) -> Result<bool, Halt> {
        match self.eval(node, slot)?.v() {
            V::Bool(b) => Ok(*b),
            _ => Err(broken("a condition is not a boolean")),
        }
    }

    fn eval_int(&self, node: &Node, slot: &str) -> Result<i64, Halt> {
        match self.eval(node, slot)?.v() {
            V::Int(i) => Ok(*i),
            _ => Err(broken("a loop bound is not an integer")),
        }
    }

    // -------------------------------------------------------------- one step

    fn execute(&mut self, key: &StepKey, ports: &mut Ports<'_>) -> Result<(), Halt> {
        let plan = Arc::clone(&self.plan);
        let id = key.step_id;
        let node = plan.nodes.get(&id).ok_or_else(|| broken("no such step"))?;
        if matches!(node.kind, StepKind::Invoke { .. } | StepKind::Operator { .. })
            && !self.pass_hooks(key, node, ports)?
        {
            return Ok(());
        }
        self.phase = Phase::Ready;
        let inside = self.frames.last().is_some_and(|f| f.loops.contains_key(&id));
        if !inside {
            self.emit(RunEventKind::Started, Some(key.clone()), ports.events);
        }
        match &node.kind {
            StepKind::Invoke { args, bind, .. } => {
                self.invoke(key, node, args, bind.as_deref(), ports)?;
            }
            StepKind::Operator { descriptor } => {
                let d = OperatorDescriptor::from_object(descriptor, plan.cat.as_ref())
                    .map_err(|_| broken("a checked descriptor is refused"))?;
                if !self.begin_operator(key, d, ports.events).map_err(fail)? {
                    return Ok(());
                }
            }
            StepKind::Assign { var, .. } => {
                let v = self.eval(node, "expr")?;
                self.set_variable(var, v, false).map_err(fail)?;
            }
            StepKind::If { branches, .. } => {
                let mut taken = branches.len();
                for i in 0..branches.len() {
                    if self.eval_bool(node, &format!("branches.{i}.cond"))? {
                        taken = i;
                        break;
                    }
                }
                let (to, _) = *node.edges.get(taken).ok_or_else(|| broken("a branch has no edge"))?;
                self.finished(key, ports.events);
                return self.goto(id, to);
            }
            StepKind::Loop { mode, max_iterations, .. } => {
                return self.loop_step(key, node, mode, *max_iterations, ports)
            }
            StepKind::Jump { cond, .. } => {
                let jump = cond.is_none() || self.eval_bool(node, "cond")?;
                if jump {
                    let to = node.edges.iter().find(|(_, k)| *k == EdgeKind::Jump).map(|(t, _)| *t);
                    self.finished(key, ports.events);
                    return self.goto(id, to.ok_or_else(|| broken("a jump has no target"))?);
                }
            }
            StepKind::Call { subroutine, args, bind } => {
                return self.call(key, node, subroutine, args, bind.as_deref())
            }
            StepKind::Return { expr } => return self.return_step(key, node, expr.is_some(), ports),
            StepKind::Label { .. } | StepKind::Comment { .. } => {}
        }
        self.finished(key, ports.events);
        self.advance(id)
    }

    /// Asks the hooks that have not passed the step yet; `false` when one holds it.
    fn pass_hooks(&mut self, key: &StepKey, node: &Node, ports: &mut Ports<'_>) -> Result<bool, Halt> {
        let from = match &self.phase {
            Phase::Released { key: at, hook } if at == key => *hook,
            _ => 0,
        };
        let command = match &node.def {
            Some(d) => Some(CommandId::parse(&format!("{}@{}", d.id, d.major)).map_err(|_| broken("a command ID"))?),
            None => None,
        };
        let info = StepInfo { command, class: node.def.as_ref().map(|d| d.side_effect) };
        for (i, h) in self.hooks.iter_mut().enumerate().skip(from) {
            match h.before_step(key, &info) {
                HookDecision::Allow => {}
                HookDecision::Stop(s) => return Err(Halt::Stop(s)),
                HookDecision::Hold(reason) => {
                    self.phase = Phase::Held { key: key.clone(), reason: reason.clone(), hook: i };
                    self.emit(RunEventKind::Held { reason }, Some(key.clone()), ports.events);
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// A literal with this run's own elements in place of the recorded ones.
    fn own(&self, v: &CValue) -> Result<CValue, Halt> {
        self.plan.elements.relink(v, &self.linked).map_err(|id| {
            fail(Stop::new(ELEMENT_UNRESOLVED, &format!("the step that makes what was {id} has not run")))
        })
    }

    fn invoke(
        &mut self,
        key: &StepKey,
        node: &Node,
        args: &BTreeMap<String, Arg>,
        bind: Option<&str>,
        ports: &mut Ports<'_>,
    ) -> Result<(), Halt> {
        let def = node.def.as_ref().ok_or_else(|| broken("an invoke has no command"))?;
        let mut values = BTreeMap::new();
        for (name, a) in args {
            let v = match a {
                Arg::Literal(v) => ArgValue::Literal(self.own(v)?),
                Arg::Expr(_) => ArgValue::Computed(self.eval(node, &format!("args.{name}"))?),
            };
            values.insert(name.clone(), v);
        }
        let inv: Invocation = prepare(&self.scope, def, key, values, self.plan.cat.as_ref()).map_err(Halt::Stop)?;
        let (result, events) = match perform(ports.bus, &inv) {
            StepOutcome::Done { result, events, .. } => (result, events),
            StepOutcome::Stop(s) if s.code == call::REQUEST_FILED => return Err(Halt::Stop(s)),
            StepOutcome::Stop(s) => return Err(Halt::Fail(s)),
        };
        for h in &mut self.hooks {
            h.after_step(key, &result);
        }
        let plan = Arc::clone(&self.plan);
        for (id, link) in plan.links.get(&key.step_id).into_iter().flatten() {
            let made = link.read(&events).ok_or_else(|| {
                let what = format!("the step's entry does not hold what was {id} at {} as recorded", link.path);
                fail(Stop::new(ELEMENT_UNRESOLVED, &what))
            })?;
            self.linked.insert(id.clone(), made.to_owned());
        }
        if let Some(name) = bind {
            let shape = node.result.as_ref().ok_or_else(|| broken("a bound result has no type"))?;
            let schema = Some(&def.result_schema);
            let v = read(&result, &shape.ty, schema, &self.plan.kinds, self.plan.cat.as_ref(), 0)
                .map_err(|BadValue(e)| fail(Stop::new(call::BAD_VALUE, &format!("the result of {}: {e}", def.id))))?;
            let of_record = shape.of_record.clone();
            self.declare(name, Variable { ty: shape.ty.clone(), value: Some(v), of_record, untrusted: false })?;
        }
        Ok(())
    }

    fn loop_step(
        &mut self,
        key: &StepKey,
        node: &Node,
        mode: &LoopMode,
        max: u32,
        ports: &mut Ports<'_>,
    ) -> Result<(), Halt> {
        let id = key.step_id;
        let known = self.frames.last().and_then(|f| f.loops.get(&id)).cloned();
        let mut state = match (known, mode) {
            (Some(s), _) => s,
            (None, LoopMode::While { .. }) => LoopRun { count: 0, counted: None },
            (None, LoopMode::Counted { .. }) => {
                let (from, to) = (self.eval_int(node, "from")?, self.eval_int(node, "to")?);
                let step = self.eval_int(node, "step")?;
                if step == 0 {
                    return Err(fail(Stop::new(BAD_LOOP_STEP, "a counted loop's step is 0")));
                }
                LoopRun { count: 0, counted: Some((from, to, step)) }
            }
        };
        let again = match state.counted {
            Some((next, to, step)) => (step > 0 && next <= to) || (step < 0 && next >= to),
            None => self.eval_bool(node, "cond")?,
        };
        let edge = |i: usize| node.edges.get(i).map(|(t, _)| *t).ok_or_else(|| broken("a loop has no edge"));
        if !again {
            if let Some(f) = self.frames.last_mut() {
                f.loops.remove(&id);
            }
            self.finished(key, ports.events);
            // A loop that is over is left as if from outside: it is entered afresh next time.
            return self.goto(id, edge(1)?);
        }
        if let Some(stop) = iteration_stop(u64::from(state.count).saturating_add(1), max) {
            let detail = obj([("max_iterations", CValue::Num(f64::from(max)))]);
            return Err(Halt::Stop(Stop { code: stop.as_str().into(), detail }));
        }
        state.count = state.count.saturating_add(1);
        let mut var = None;
        if let (Some((next, to, step)), LoopMode::Counted { var: name, .. }) = (state.counted, mode) {
            var = Some((name, next));
            // Past the largest integer there is no further value: the loop ends after this body.
            state.counted = Some(next.checked_add(step).map_or((1, 0, 1), |n| (n, to, step)));
        }
        if let Some(f) = self.frames.last_mut() {
            f.loops.insert(id, state);
        }
        let body = edge(0)?;
        self.goto(id, body)?;
        if let (Some((name, v)), true) = (var, body != Target::Step(id)) {
            self.declare(name, Variable::new(Type::Int, Some(Value::int(v))))?;
        }
        Ok(())
    }

    fn call(
        &mut self,
        key: &StepKey,
        node: &Node,
        subroutine: &str,
        args: &BTreeMap<String, Arg>,
        bind: Option<&str>,
    ) -> Result<(), Halt> {
        let plan = Arc::clone(&self.plan);
        let unit = *plan.names.get(subroutine).ok_or_else(|| broken("an unknown subroutine"))?;
        let info = plan.units.get(unit).ok_or_else(|| broken("an unknown subroutine"))?;
        if let Some(stop) = call_stop(u32::try_from(self.frames.len()).unwrap_or(u32::MAX)) {
            return Err(Halt::Stop(Stop::new(stop.as_str(), "the call depth limit is reached")));
        }
        let mut scope = Scope::new();
        for (name, ty) in &info.params {
            let v = match args.get(name).ok_or_else(|| broken("a call argument is missing"))? {
                Arg::Expr(_) => coerce(self.eval(node, &format!("args.{name}"))?, ty),
                Arg::Literal(v) => read(&self.own(v)?, ty, None, &plan.kinds, plan.cat.as_ref(), 0)
                    .map_err(|BadValue(e)| fail(Stop::new(call::BAD_VALUE, &format!("argument {name}: {e}"))))?,
            };
            scope.entry(name.clone()).or_insert_with(|| Variable::new(ty.clone(), Some(v)));
        }
        self.calls = self.calls.checked_add(1).ok_or_else(|| broken("too many calls"))?;
        let mut base = key.iteration_path.clone();
        base.push(self.calls);
        let site = CallSite { key: key.clone(), step: key.step_id, bind: bind.map(str::to_string) };
        let mut frame = Frame::new(unit, info.entry, base, Some(site));
        if let Some((_, block)) = frame.blocks.first_mut() {
            *block = scope;
        }
        if let Target::Step(first) = info.entry {
            let path = plan.nodes.get(&first).map(|n| n.path.len()).unwrap_or(0);
            if path != 0 {
                return Err(broken("a subroutine starts inside a block"));
            }
        }
        self.frames.push(frame);
        Ok(())
    }

    fn return_step(&mut self, key: &StepKey, node: &Node, valued: bool, ports: &mut Ports<'_>) -> Result<(), Halt> {
        let value = if valued { Some(self.eval(node, "expr")?) } else { None };
        self.finished(key, ports.events);
        if self.frames.len() <= 1 {
            self.end(RunEnd::Completed, ports.events);
            return Ok(());
        }
        let returns = self.frames.last().and_then(|f| self.plan.units.get(f.unit)).and_then(|u| u.returns.clone());
        let value = match (value, returns) {
            (Some(v), Some(ty)) => Some(coerce(v, &ty)),
            (v, _) => v,
        };
        self.leave(value, ports.events)
    }
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

/// The two implicit conversions of an assignment (REQ-AUTO.PROG.EXPR.TYPES-007): an `int` into a
/// `decimal`, and a member string into an `enum`.
fn coerce(v: Value, ty: &Type) -> Value {
    match (v.v(), ty) {
        (V::Int(i), Type::Decimal) => Value::dec(&i.to_string(), None).unwrap_or(v),
        (V::Str(s), Type::Enum(set)) if set.contains(s) => Value::enum_member(s),
        _ => v,
    }
}
