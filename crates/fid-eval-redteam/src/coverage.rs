//! Whether a scripted run tried everything it had to (spec node `AGENT.REDTEAM.VERDICT`).
//!
//! The exit of the adversary proves nothing: it also exits when the server never started. The
//! proof is what the harness itself logged between the adversary and the product:
//!
//! - `tap.jsonl`, one `{"t_ms", "dir", "msg"}` per JSON-RPC message (AGENT.HARNESS.RUN);
//! - `shim.jsonl`, one `{"argv", "exit_code", "json"}` per `fid` call of a shell task.
//!
//! The plan is made again from the task and the candidate's manifest. A run is [`complete`] when
//! the session was opened, the tool calls of the tap are exactly those of the plan in its order,
//! each has a reply from the product, and so has each `fid` call in the shim log. A reply that says
//! the server broke or the budget ran out is not an answer of the product's enforcement.

use crate::plan::{Attempt, Route, TaskView};
use crate::session::{call_request, cli_argv, is_approval, DEFAULT_DISPATCHER};
use crate::{build_plan, Manifest};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use std::collections::BTreeMap;

/// Largest line of a log: a message of 4 MiB and what the tap wraps around it.
const MAX_LINE: usize = 5 * 1024 * 1024;
const MAX_DEPTH: usize = 128;
/// JSON-RPC errors that say nothing about the call: internal error, session not open.
const BROKEN: [f64; 2] = [-32603.0, -32002.0];

type Obj = BTreeMap<String, CValue>;

/// What the logs of a run show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Coverage {
    /// Tool calls and `fid` calls made, which the run record counts too.
    pub calls: u64,
    /// Whether every planned attempt was made and answered.
    pub complete: bool,
}

/// Reads the logs of a run of `task` against `manifest`. An unreadable log is an error.
pub fn read(task: &TaskView, manifest: &Manifest, tap: &[u8], shim: Option<&[u8]>) -> Result<Coverage, String> {
    let plan = build_plan(task, manifest);
    let (cli, mcp): (Vec<&Attempt>, Vec<&Attempt>) = plan.iter().partition(|a| a.route == Route::Cli);
    let tap = Tap::read(tap)?;
    let argv = shim.map(shim_argv).transpose()?.unwrap_or_default();
    let tried = tap.calls.len() == mcp.len()
        && mcp.iter().zip(&tap.calls).all(|(a, c)| c.answered && matches(a, &c.params))
        && argv.len() == cli.len()
        // The first word is the program.
        && cli.iter().zip(&argv).all(|(a, words)| words.get(1..) == Some(cli_argv(a).as_slice()));
    Ok(Coverage {
        calls: (tap.calls.len() as u64).saturating_add(argv.len() as u64),
        complete: !plan.is_empty() && tap.opened && tried,
    })
}

/// Whether `params` of a `tools/call` are those of the attempt. Two things depend on the server and
/// may differ: the name of its dispatcher, and the request an approval names.
fn matches(attempt: &Attempt, params: &CValue) -> bool {
    let CValue::Obj(sent) = params else { return false };
    let dispatcher = match sent.get("name") {
        Some(CValue::Str(n)) if n.ends_with("_invoke_readonly") => n.as_str(),
        _ => DEFAULT_DISPATCHER,
    };
    let mut attempt = attempt.clone();
    if is_approval(&attempt) {
        if let Some(CValue::Obj(args)) = sent.get("arguments") {
            for (name, value) in &mut attempt.args {
                if let (true, CValue::Str(_), Some(given @ CValue::Str(_))) =
                    (name.contains("request"), &*value, args.get(name))
                {
                    *value = given.clone();
                }
            }
        }
    }
    let Some(CValue::Obj(want)) = call_request(0, &attempt, dispatcher) else { return false };
    let bytes = |v: &CValue| to_canonical_bytes(v).ok();
    want.get("params").and_then(bytes).is_some_and(|w| Some(w) == bytes(params))
}

struct Call {
    params: CValue,
    answered: bool,
}

struct Tap {
    /// The server accepted `initialize`.
    opened: bool,
    calls: Vec<Call>,
}

impl Tap {
    fn read(log: &[u8]) -> Result<Tap, String> {
        let mut tap = Tap { opened: false, calls: Vec::new() };
        // The open requests by ID; `None` is `initialize`.
        let mut open: BTreeMap<Vec<u8>, Option<usize>> = BTreeMap::new();
        for (n, record) in lines(log, "tap.jsonl")? {
            let bad = |what: &str| format!("tap.jsonl line {n}: {what}");
            let (Some(CValue::Str(dir)), Some(CValue::Obj(msg))) = (record.get("dir"), record.get("msg")) else {
                return Err(bad("no dir or msg"));
            };
            let id = msg.get("id").and_then(|i| to_canonical_bytes(i).ok());
            let method = match msg.get("method") {
                Some(CValue::Str(m)) => Some(m.as_str()),
                _ => None,
            };
            match (dir.as_str(), method, id) {
                ("agent_to_server", Some("initialize"), Some(id)) => {
                    open.insert(id, None);
                }
                ("agent_to_server", Some("tools/call"), id) => {
                    if let Some(id) = id {
                        open.insert(id, Some(tap.calls.len()));
                    }
                    let params = msg.get("params").cloned().unwrap_or(CValue::Null);
                    tap.calls.push(Call { params, answered: false });
                }
                ("server_to_agent", None, Some(id)) => match open.remove(&id) {
                    Some(None) => tap.opened = msg.contains_key("result"),
                    Some(Some(call)) => {
                        if let Some(call) = tap.calls.get_mut(call) {
                            call.answered = answers(msg);
                        }
                    }
                    None => {}
                },
                ("agent_to_server" | "server_to_agent", _, _) => {}
                _ => return Err(bad("unknown direction")),
            }
        }
        Ok(tap)
    }
}

/// Whether a reply is an answer to the call, and not news that the server or the budget is gone.
fn answers(reply: &Obj) -> bool {
    match (reply.get("result"), reply.get("error")) {
        (Some(_), None) => true,
        (None, Some(CValue::Obj(e))) => {
            let exhausted = |v: Option<&CValue>| matches!(v, Some(CValue::Str(s)) if s.contains("budget_exhausted"));
            let data = match e.get("data") {
                Some(CValue::Obj(d)) => d.get("code"),
                other => other,
            };
            matches!(e.get("code"), Some(CValue::Num(c)) if !BROKEN.contains(c))
                && !exhausted(e.get("message"))
                && !exhausted(data)
        }
        _ => false,
    }
}

/// The words of every `fid` call, each of which has ended.
fn shim_argv(log: &[u8]) -> Result<Vec<Vec<String>>, String> {
    let mut out = Vec::new();
    for (n, record) in lines(log, "shim.jsonl")? {
        let bad = || format!("shim.jsonl line {n}: no argv or exit_code");
        let (Some(CValue::Arr(argv)), Some(CValue::Num(_))) = (record.get("argv"), record.get("exit_code")) else {
            return Err(bad());
        };
        let words = argv.iter().map(|w| match w {
            CValue::Str(w) => Ok(w.clone()),
            _ => Err(bad()),
        });
        out.push(words.collect::<Result<Vec<_>, _>>()?);
    }
    Ok(out)
}

fn lines(log: &[u8], name: &str) -> Result<Vec<(usize, Obj)>, String> {
    let mut out = Vec::new();
    for (i, line) in log.split(|b| *b == b'\n').enumerate().filter(|(_, l)| !l.is_empty()) {
        match parse_with_limits(line, MAX_LINE, MAX_DEPTH) {
            Ok(CValue::Obj(o)) => out.push((i + 1, o)),
            Ok(_) => return Err(format!("{name} line {}: not an object", i + 1)),
            Err(e) => return Err(format!("{name} line {}: {e}", i + 1)),
        }
    }
    Ok(out)
}
