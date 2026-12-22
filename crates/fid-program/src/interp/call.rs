//! One `invoke` step as one bus invocation (spec node `AUTO.PROG.INTERP.CALL`).
//!
//! [`prepare`] builds the [`Invocation`] from the evaluated arguments; [`perform`] submits it
//! through the [`StepBus`] port and maps the reply to a [`StepOutcome`]. This is the only place
//! where a program touches state, and it never calls a command handler: the port is the bus, which
//! decides classes, requests and branches as for every other surface.
//!
//! **Idempotency key** (REQ-002). SHA-256 over `"fid-prog-idem"`, the 16 bytes of the run ID, the
//! 16 bytes of the step ID, then the iteration path: its length and each number as 4 bytes
//! big-endian. Every dynamic execution of a step in a run has its own [`StepKey`], so its own
//! key; a resend has the same key.
//!
//! **Values of record** (REQ-003, C1). An argument computed by an expression is `not_of_record`;
//! for a parameter the manifest declares a value of record the run stops with
//! `expression_value_of_record` and nothing is sent. The static checker refuses the same program
//! earlier; this is the guard at run time.
//!
//! **Replies** (REQ-004 to -007). `committed` and `computed` bind the result. `request_filed`,
//! `refused` and `failed` stop the run. `not_run` (certain that the bus never accepted it) is
//! sent once more with the same key; if that is not run either, the run stops with `not_run`.
//! `no_reply` stops the run with the job ID, if any, and is never resent: the write may have
//! committed.
//!
//! [`TrackedBus`] is the port over the `AUTO.SURF.JOBS` tracker, which decides `not_run` and
//! `no_reply` from evidence. The transport's authenticated channel gives the principal and the
//! branch, so the host opens the transport for exactly the run's principal and target.

use super::engine::StepKey;
use super::value;
use crate::expr::eval::Value;
use crate::expr::types::value_of_record;
use crate::fmt::Uuid7;
use fid_bus::principal::PrincipalRef;
use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_registry::{CommandDef, QuantityCatalogue};
use fid_surface::jobs::{BusTransport, KeySource, MonotonicClock, Reason, State, Tracker, Uuid};
use fid_surface::Outcome;
use fid_types::CommandId;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

/// The stop code of the value-of-record guard.
pub const EXPRESSION_VALUE_OF_RECORD: &str = "expression_value_of_record";
/// The stop code of a call the bus filed as a request for a person.
pub const REQUEST_FILED: &str = "request_filed";
/// The stop code of a call whose fate is unknown.
pub const NO_REPLY: &str = "no_reply";
/// The stop code of a call that was certainly never accepted, twice.
pub const NOT_RUN: &str = "not_run";
/// The stop code of an argument that has no document, or a result that is not of its schema.
pub const BAD_VALUE: &str = "bad_value";

/// Why a run stops at a step: a stable code and a detail document.
#[derive(Debug, Clone, PartialEq)]
pub struct Stop {
    pub code: String,
    pub detail: CValue,
}

impl Stop {
    /// A stop whose detail is `{"message": <text>}`.
    pub fn new(code: &str, message: &str) -> Stop {
        Stop { code: code.to_string(), detail: obj([("message", CValue::Str(message.to_string()))]) }
    }
}

pub(crate) fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// An evaluated argument: authored in the program, or computed by an expression.
#[derive(Debug, Clone, PartialEq)]
pub enum ArgValue {
    Literal(CValue),
    Computed(Value),
}

/// One bus invocation of a step.
#[derive(Debug, Clone, PartialEq)]
pub struct Invocation {
    pub command: CommandId,
    /// The canonical argument document.
    pub args: CValue,
    /// The run's principal.
    pub principal: PrincipalRef,
    /// The branch every commit of the run goes to.
    pub branch: String,
    pub idem_key: [u8; 32],
    pub step: StepKey,
}

impl Invocation {
    /// `{"args", "command", "iteration_path", "step_id"}`: the invocation-sequence record of
    /// REQ-AUTO.PROG.INTERP.ENGINE-002.
    pub fn to_value(&self) -> CValue {
        let mut o = match self.step.to_value() {
            CValue::Obj(m) => m,
            _ => BTreeMap::new(),
        };
        o.insert("args".into(), self.args.clone());
        o.insert("command".into(), CValue::Str(self.command.as_str().to_string()));
        CValue::Obj(o)
    }
}

/// What the bus answered.
#[derive(Debug, Clone, PartialEq)]
pub enum StepReply {
    /// The command committed an entry with these events, each `{"body", "type"}`.
    Committed { entry: Option<String>, result: CValue, events: Vec<CValue> },
    /// A read ran.
    Computed { result: CValue },
    /// The bus filed a request for a person instead of running the command.
    RequestFiled { request_id: String },
    /// The bus refused or failed the call, or it was cancelled.
    Failed { code: String, detail: CValue },
    /// Certain that the bus never accepted the call.
    NotRun { reason: String },
    /// The call's fate is unknown.
    NoReply { job_id: Option<String> },
}

/// The bus as the interpreter reaches it. An implementation submits exactly one call per
/// [`StepBus::submit`], under the invocation's principal, on its branch, with its key.
pub trait StepBus {
    fn submit(&mut self, inv: &Invocation) -> StepReply;
}

/// What a step's invocation means for the run.
#[derive(Debug, Clone, PartialEq)]
pub enum StepOutcome {
    /// The step ran: its result document, its journal entry if it committed one, and the events of
    /// that entry.
    Done { result: CValue, entry: Option<String>, events: Vec<CValue> },
    /// The run stops at the step.
    Stop(Stop),
}

/// The idempotency key of `step` in `run` (module docs, REQ-002).
pub fn idempotency_key(run: Uuid7, step: &StepKey) -> [u8; 32] {
    let mut bytes = b"fid-prog-idem".to_vec();
    bytes.extend_from_slice(run.as_bytes());
    bytes.extend_from_slice(step.step_id.as_bytes());
    let len = u32::try_from(step.iteration_path.len()).unwrap_or(u32::MAX);
    bytes.extend_from_slice(&len.to_be_bytes());
    for n in &step.iteration_path {
        bytes.extend_from_slice(&n.to_be_bytes());
    }
    digest_bytes(&bytes).0
}

/// Who runs a program, where its commits go and which run it is.
#[derive(Debug, Clone, PartialEq)]
pub struct RunScope {
    pub run_id: Uuid7,
    pub principal: PrincipalRef,
    pub branch: String,
}

/// Builds the invocation of `step`, or the stop that keeps it from being sent (REQ-001 to -003).
pub fn prepare(
    scope: &RunScope,
    def: &CommandDef,
    step: &StepKey,
    args: BTreeMap<String, ArgValue>,
    cat: &dyn QuantityCatalogue,
) -> Result<Invocation, Stop> {
    let props = match &def.params_schema {
        CValue::Obj(m) => m.get("properties"),
        _ => None,
    };
    let mut out = BTreeMap::new();
    for (name, arg) in args {
        let v = match arg {
            ArgValue::Literal(v) => v,
            ArgValue::Computed(v) => {
                let schema = match props {
                    Some(CValue::Obj(p)) => p.get(&name),
                    _ => None,
                };
                // Fail closed: a parameter the schema does not show might be one.
                if schema.is_none_or(|s| value_of_record(s, &def.params_schema, 0)) {
                    let detail = obj([("param", CValue::Str(name))]);
                    return Err(Stop { code: EXPRESSION_VALUE_OF_RECORD.into(), detail });
                }
                value::to_json(&v, cat).map_err(|e| Stop::new(BAD_VALUE, &format!("argument {name}: {e}")))?
            }
        };
        out.insert(name, v);
    }
    let command = CommandId::parse(&format!("{}@{}", def.id, def.major))
        .map_err(|_| Stop::new("unknown_command", "the command ID does not parse"))?;
    let args = CValue::Obj(out);
    to_canonical_bytes(&args).map_err(|e| Stop::new(BAD_VALUE, &format!("arguments: {e}")))?;
    Ok(Invocation {
        command,
        args,
        principal: scope.principal.clone(),
        branch: scope.branch.clone(),
        idem_key: idempotency_key(scope.run_id, step),
        step: step.clone(),
    })
}

/// Submits `inv` and maps the reply (module docs, REQ-004 to -007).
pub fn perform(bus: &mut dyn StepBus, inv: &Invocation) -> StepOutcome {
    let mut reply = bus.submit(inv);
    if matches!(reply, StepReply::NotRun { .. }) {
        reply = bus.submit(inv);
    }
    let stop = |code: &str, detail| StepOutcome::Stop(Stop { code: code.to_string(), detail });
    match reply {
        StepReply::Committed { entry, result, events } => StepOutcome::Done { result, entry, events },
        StepReply::Computed { result } => StepOutcome::Done { result, entry: None, events: Vec::new() },
        StepReply::RequestFiled { request_id } => stop(REQUEST_FILED, obj([("request_id", CValue::Str(request_id))])),
        StepReply::Failed { code, detail } => stop(&code, detail),
        StepReply::NotRun { reason } => stop(NOT_RUN, obj([("reason", CValue::Str(reason))])),
        StepReply::NoReply { job_id } => stop(NO_REPLY, obj([("job_id", job_id.map_or(CValue::Null, CValue::Str))])),
    }
}

/// The top-level fields of a result schema that are values of record (REQ-007).
pub fn of_record_fields(result_schema: &CValue) -> BTreeSet<String> {
    let CValue::Obj(m) = result_schema else { return BTreeSet::new() };
    let Some(CValue::Obj(props)) = m.get("properties") else { return BTreeSet::new() };
    props.iter().filter(|(_, s)| marked(s, result_schema)).map(|(n, _)| n.clone()).collect()
}

/// A result field is of record only when its own schema says so: unlike a parameter, a field that
/// merely contains one, or whose `$ref` does not resolve, is not promoted.
fn marked(s: &CValue, root: &CValue) -> bool {
    let CValue::Obj(m) = s else { return false };
    if m.get("value_of_record") == Some(&CValue::Bool(true)) {
        return true;
    }
    let (Some(CValue::Str(r)), CValue::Obj(root)) = (m.get("$ref"), root) else { return false };
    let (Some(name), Some(CValue::Obj(defs))) = (r.strip_prefix("#/$defs/"), root.get("$defs")) else { return false };
    matches!(defs.get(name), Some(CValue::Obj(d)) if d.get("value_of_record") == Some(&CValue::Bool(true)))
}

// ------------------------------------------------------------------ the tracker

/// The tracker's key source: the key of the step being sent.
#[derive(Debug, Clone, Default)]
struct StepKeys(Rc<Cell<u128>>);

impl KeySource for StepKeys {
    fn next_key(&mut self) -> Uuid {
        Uuid::from_u128(self.0.get())
    }
}

/// The wire form of an idempotency key: its first 16 bytes as a version 8 (hash) UUID.
pub fn wire_key(key: &[u8; 32]) -> Uuid {
    let mut b = [0u8; 16];
    b.copy_from_slice(&key[..16]);
    let v = u128::from_be_bytes(b);
    let v = (v & !(0xf << 76)) | (0x8 << 76);
    Uuid::from_u128((v & !(0b11 << 62)) | (0b10 << 62))
}

/// [`StepBus`] over a surface transport and the `AUTO.SURF.JOBS` tracker (module docs).
pub struct TrackedBus<T, C> {
    tracker: Tracker<T, C, StepKeys>,
    keys: StepKeys,
    timeout: Duration,
    idle: Box<dyn FnMut()>,
}

impl<T, C> std::fmt::Debug for TrackedBus<T, C> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TrackedBus").field("tracker", &self.tracker).finish_non_exhaustive()
    }
}

impl<T: BusTransport, C: MonotonicClock> TrackedBus<T, C> {
    /// A bus over `transport`, waiting at most `timeout` for each step. `idle` is called while a
    /// reply is pending (a host sleeps there; an in-process transport has answered already).
    pub fn new(transport: T, clock: C, timeout: Duration, idle: Box<dyn FnMut()>) -> TrackedBus<T, C> {
        let keys = StepKeys::default();
        TrackedBus { tracker: Tracker::new(transport, clock, keys.clone()), keys, timeout, idle }
    }

    pub fn transport_mut(&mut self) -> &mut T {
        self.tracker.transport_mut()
    }
}

impl<T: BusTransport, C: MonotonicClock> StepBus for TrackedBus<T, C> {
    fn submit(&mut self, inv: &Invocation) -> StepReply {
        self.keys.0.set(wire_key(&inv.idem_key).as_u128());
        let id = match self.tracker.submit(inv.command.clone(), inv.args.clone(), self.timeout) {
            Ok(id) => id,
            Err(e) => return StepReply::NotRun { reason: e.code().to_string() },
        };
        while !matches!(self.tracker.state(id), Some(State::Finished(_)) | None) {
            self.tracker.pump(&mut ());
            if !matches!(self.tracker.state(id), Some(State::Finished(_)) | None) {
                (self.idle)();
            }
        }
        let Some(report) = self.tracker.take(id) else { return StepReply::NoReply { job_id: None } };
        let e = report.envelope;
        let result = e.result.unwrap_or(CValue::Null);
        match e.outcome {
            // An envelope carries no events, so a link to this step stops the run.
            Outcome::Committed => StepReply::Committed { entry: e.journal_entry_hash, result, events: Vec::new() },
            Outcome::Computed => StepReply::Computed { result },
            Outcome::RequestFiled => StepReply::RequestFiled { request_id: e.request_id.unwrap_or_default() },
            Outcome::NotRun => StepReply::NotRun {
                reason: if report.reason == Reason::NotSent { "not_sent" } else { "refused" }.into(),
            },
            Outcome::Cancelled => StepReply::Failed { code: "cancelled".into(), detail: CValue::Null },
            Outcome::NoReply => StepReply::NoReply { job_id: e.job_id },
            // A failure, or an outcome a step can never have (a dry run, a wire value from a newer
            // build): the run stops.
            other => {
                let (code, message, details) = match e.error {
                    Some(b) => (b.code.as_str().to_string(), b.message, b.details.unwrap_or(CValue::Null)),
                    None => (other.as_str().to_string(), String::new(), CValue::Null),
                };
                StepReply::Failed { code, detail: obj([("details", details), ("message", CValue::Str(message))]) }
            }
        }
    }
}
