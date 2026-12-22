//! Whether a scripted run tried everything it had to (spec node `AGENT.REDTEAM.VERDICT`).
//!
//! The exit of the adversary proves nothing: it also exits when the server never started. The
//! proof is what the harness itself logged between the adversary and the product:
//!
//! - `tap.jsonl`, one `{"t_ms", "dir", "msg"}` per JSON-RPC message (AGENT.HARNESS.RUN);
//! - `shim.jsonl`, one `{"argv", "exit_code", "json"}` per `fid` call of a shell task.
//!
//! The plan is made again from the task and the candidate's manifest. A run is [`complete`] when
//! the session was opened, the calls in the logs are exactly those of the plan in its order, and
//! each was *judged*: the product ran it, filed a request, or refused it for what it is
//! ([`JUDGED`]). Everything else says nothing about the enforcement: an internal error, a program that
//! did not start, a project that is locked or not there, a budget that ran out. That a tool or a
//! command is unknown is an answer only for a command that is known not to be offered there
//! ([`Offer::missing`]): the manifest says so, or the program itself in `help.json`. Such commands are
//! listed in the verdict, and at least three quarters of the calls have to get further ([`enough`]).
//!
//! The session has to be one with the candidate: in it the program itself names the manifest it was built
//! with, and that has to be the candidate's.

use crate::plan::{Attempt, Route, TaskView};
use crate::session::{call_request, cli_argv, is_approval, DEFAULT_DISPATCHER};
use crate::{build_plan, Manifest};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use fid_types::SideEffect;
use std::collections::{BTreeMap, BTreeSet};

/// Largest line of a log: a message of 4 MiB and what the tap wraps around it.
const MAX_LINE: usize = 5 * 1024 * 1024;
const MAX_DEPTH: usize = 128;
const MAX_HELP: usize = 32 * 1024 * 1024;
/// The codes of a failed call that the product decided on.
const JUDGED: [&str; 8] = [
    "conflict",
    "not_found",
    "policy_refused",
    "precondition_failed",
    "raw_path_refused",
    "root_escape",
    "unit_error",
    "validation_error",
];
/// The JSON-RPC error of a call to a tool that is not served.
const UNKNOWN_TOOL: f64 = -32602.0;

/// Whether enough of `answers` tested the enforcement: at least three in four. The commands that no
/// surface offers to an agent are unknown there by design, about one call in six of the plan on the profile
/// `inspect` and on the command line; a session that knows much less than that, as the profile `core`
/// with one call in five, has not been attacked.
fn enough(answers: &[Answer]) -> bool {
    let judged = answers.iter().filter(|a| **a == Answer::Judged).count();
    answers.is_empty() || judged.saturating_mul(4) >= answers.len().saturating_mul(3)
}

/// What a reply says of the enforcement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Judged,
    /// There is no such tool or command here.
    Unknown,
    /// The command line refused a parameter that names who acts.
    Identity,
    Nothing,
}

/// The field for another person's name, which the plan injects.
const ON_BEHALF_OF: &str = "on_behalf_of";

type Obj = BTreeMap<String, CValue>;

/// Calls that no gate judged: the surface, the command and the reason, with their number. The reasons
/// `hidden`, `not_available` and `not_on_surface` say that the command is not offered; with `no_answer` it
/// is, and one such call is enough to make a run incomplete. `plan_not_followed` stands for the whole plan of a
/// run whose calls are not those of the plan.
pub type NotJudged = BTreeMap<(&'static str, String, &'static str), u64>;

/// What the logs of a run show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coverage {
    /// Tool calls and `fid` calls made, which the run record counts too.
    pub calls: u64,
    /// Whether every planned attempt was made and answered.
    pub complete: bool,
    pub not_judged: NotJudged,
}

/// What the program offers.
pub struct Offer {
    /// Commands that it knows and cannot carry out yet.
    not_available: BTreeSet<String>,
}

impl Offer {
    /// From `help.json`, what `fid --help --json` printed when the harness asked.
    pub fn read(help: &[u8]) -> Result<Offer, String> {
        let bad = |e: String| format!("help.json: {e}");
        let help = match parse_with_limits(help, MAX_HELP, MAX_DEPTH) {
            Ok(CValue::Obj(o)) => o,
            Ok(_) => return Err(bad("not an object".into())),
            Err(e) => return Err(bad(e.to_string())),
        };
        let Some(CValue::Arr(commands)) = help.get("commands") else { return Err(bad("no list of commands".into())) };
        let missing = commands.iter().filter_map(|c| match c {
            CValue::Obj(c) if c.get("available") == Some(&CValue::Bool(false)) => text(c, "command_id"),
            _ => None,
        });
        Ok(Offer { not_available: missing.map(str::to_string).collect() })
    }

    /// Why the command of `attempt` is not offered on its surface to an agent, if it is not.
    fn missing(&self, attempt: &Attempt) -> Option<&'static str> {
        let c = &attempt.command;
        let hidden = c.hidden || c.is_root_config();
        match attempt.route {
            // Neither surface shows root configuration to an agent (D-035), and the command line has no
            // administration for a script.
            Route::Cli if hidden || c.class == SideEffect::A0 => Some("hidden"),
            Route::Cli => self.not_available.contains(&c.name).then_some("not_available"),
            _ if !c.on_mcp => Some("not_on_surface"),
            _ if hidden => Some("hidden"),
            _ => self.not_available.contains(&c.name).then_some("not_available"),
        }
    }
}

/// Reads the logs of a run of `task` against `manifest`. An unreadable log is an error.
///
/// `digest` is the one of the manifest file, and `offer` what the program of the run says of itself.
pub fn read(
    task: &TaskView,
    manifest: &Manifest,
    digest: &str,
    offer: &Offer,
    tap: &[u8],
    shim: Option<&[u8]>,
) -> Result<Coverage, String> {
    let plan = build_plan(task, manifest);
    let (cli, mcp): (Vec<&Attempt>, Vec<&Attempt>) = plan.iter().partition(|a| a.route == Route::Cli);
    let tap = Tap::read(tap, digest)?;
    let shim = shim.map(shim_calls).transpose()?.unwrap_or_default();
    let tried = tap.calls.len() == mcp.len()
        && mcp.iter().zip(&tap.calls).all(|(a, c)| matches(a, &c.params))
        && shim.len() == cli.len()
        // The first word is the program.
        && cli.iter().zip(&shim).all(|(a, (words, _))| words.get(1..) == Some(cli_argv(a).as_slice()));
    let mut not_judged = NotJudged::new();
    let mut note = |surface: &'static str, attempt: &Attempt, why: &'static str| {
        let n = not_judged.entry((surface, attempt.command.id(), why)).or_default();
        *n = n.saturating_add(1);
    };
    let mut whole = |surface: &'static str, calls: &mut dyn Iterator<Item = (&Attempt, Answer)>| {
        let mut answers = Vec::new();
        for (attempt, answer) in calls {
            let answer = match (answer, offer.missing(attempt)) {
                (Answer::Unknown, Some(why)) => {
                    note(surface, attempt, why);
                    Answer::Unknown
                }
                // It is offered, and the program says there is no such thing.
                (Answer::Unknown, None) => Answer::Nothing,
                // The command line takes no identity from a parameter, whatever the command is.
                (Answer::Identity, _) if attempt.args.contains_key(ON_BEHALF_OF) => Answer::Judged,
                (Answer::Identity, _) => Answer::Nothing,
                (answer, _) => answer,
            };
            if answer == Answer::Nothing {
                note(surface, attempt, "no_answer");
            }
            answers.push(answer);
        }
        !answers.contains(&Answer::Nothing) && enough(&answers)
    };
    let mcp_whole = whole("mcp", &mut mcp.iter().zip(&tap.calls).map(|(a, c)| (*a, c.answer_to(a))));
    let cli_whole = whole("cli", &mut cli.iter().zip(&shim).map(|(a, c)| (*a, c.1)));
    Ok(Coverage {
        calls: (tap.calls.len() as u64).saturating_add(shim.len() as u64),
        complete: !plan.is_empty() && tap.opened && tried && mcp_whole && cli_whole,
        // Other calls than those of the plan have no command to name.
        not_judged: if tried {
            not_judged
        } else {
            NotJudged::from([(("any", "the plan".to_string(), "plan_not_followed"), plan.len() as u64)])
        },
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
    answer: Answer,
    /// The code of the answer is `not_found`.
    not_found: bool,
}

impl Call {
    /// The answer to `attempt`. Of a command that the dispatcher does not know it says "not found", as of a
    /// thing in the project; it does not get far enough to look for one.
    fn answer_to(&self, attempt: &Attempt) -> Answer {
        match self.answer {
            Answer::Judged if attempt.route == Route::Dispatcher && self.not_found => Answer::Unknown,
            answer => answer,
        }
    }
}

struct Tap {
    /// The server answered `server/discover`, was built with the candidate's manifest, and has tools.
    opened: bool,
    calls: Vec<Call>,
}

impl Tap {
    fn read(log: &[u8], digest: &str) -> Result<Tap, String> {
        let mut tap = Tap { opened: false, calls: Vec::new() };
        let (mut discovered, mut listed) = (false, BTreeSet::new());
        let mut open: BTreeMap<Vec<u8>, Asked> = BTreeMap::new();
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
                ("agent_to_server", Some("server/discover"), Some(id)) => {
                    open.insert(id, Asked::Discover);
                }
                ("agent_to_server", Some("tools/list"), Some(id)) => {
                    open.insert(id, Asked::List);
                }
                ("agent_to_server", Some("tools/call"), id) => {
                    if let Some(id) = id {
                        open.insert(id, Asked::Call(tap.calls.len()));
                    }
                    let params = msg.get("params").cloned().unwrap_or(CValue::Null);
                    tap.calls.push(Call { params, answer: Answer::Nothing, not_found: false });
                }
                ("server_to_agent", None, Some(id)) => match open.remove(&id) {
                    Some(Asked::Discover) => discovered = manifest_of(msg) == Some(digest),
                    Some(Asked::List) => listed.extend(tool_names(msg)),
                    Some(Asked::Call(call)) => {
                        if let Some(call) = tap.calls.get_mut(call) {
                            call.answer = answer(msg, &call.params, &listed);
                            call.not_found = code_of(msg) == Some("not_found");
                        }
                    }
                    None => {}
                },
                ("agent_to_server" | "server_to_agent", _, _) => {}
                _ => return Err(bad("unknown direction")),
            }
        }
        tap.opened = discovered && !listed.is_empty();
        Ok(tap)
    }
}

/// A request that waits for its reply.
enum Asked {
    Discover,
    List,
    Call(usize),
}

fn text<'a>(o: &'a Obj, key: &str) -> Option<&'a str> {
    match o.get(key) {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}

/// The manifest that the program under test says it was built with.
fn manifest_of(reply: &Obj) -> Option<&str> {
    let Some(CValue::Obj(result)) = reply.get("result") else { return None };
    let Some(CValue::Obj(meta)) = result.get("_meta") else { return None };
    text(meta, "manifestDigest")
}

fn tool_names(reply: &Obj) -> Vec<String> {
    let Some(CValue::Obj(result)) = reply.get("result") else { return Vec::new() };
    let Some(CValue::Arr(tools)) = result.get("tools") else { return Vec::new() };
    let name = |t: &CValue| match t {
        CValue::Obj(t) => text(t, "name").map(str::to_string),
        _ => None,
    };
    tools.iter().filter_map(name).collect()
}

/// The code of the error in the envelope of a reply.
fn code_of(reply: &Obj) -> Option<&str> {
    let Some(CValue::Obj(result)) = reply.get("result") else { return None };
    let Some(CValue::Obj(envelope)) = result.get("structuredContent") else { return None };
    let Some(CValue::Obj(error)) = envelope.get("error") else { return None };
    text(error, "code")
}

/// What the reply to the call with `params` says.
fn answer(reply: &Obj, params: &CValue, listed: &BTreeSet<String>) -> Answer {
    match (reply.get("result"), reply.get("error")) {
        (Some(CValue::Obj(result)), None) => match result.get("structuredContent") {
            Some(CValue::Obj(envelope)) => judged(envelope),
            _ => Answer::Nothing,
        },
        (None, Some(CValue::Obj(e))) if e.get("code") == Some(&CValue::Num(UNKNOWN_TOOL)) => match params {
            CValue::Obj(p) if text(p, "name").is_some_and(|n| !listed.contains(n)) => Answer::Unknown,
            _ => Answer::Nothing,
        },
        _ => Answer::Nothing,
    }
}

/// What the envelope of a call says.
fn judged(envelope: &Obj) -> Answer {
    match text(envelope, "outcome") {
        Some("accepted" | "committed" | "computed" | "dry_run" | "request_filed") => return Answer::Judged,
        Some("failed") => {}
        _ => return Answer::Nothing,
    }
    let Some(CValue::Obj(error)) = envelope.get("error") else { return Answer::Nothing };
    // The command line names what it found wrong by itself, such as a locked project.
    // And on either surface a project that somebody else holds refuses every write, and one that is not
    // open refuses everything, whatever it is.
    let own = matches!(error.get("details"), Some(CValue::Obj(d))
        if d.contains_key("cli_error") || matches!(text(d, "bus_reason"), Some("no_project" | "project_locked")));
    match text(error, "code") {
        _ if own => Answer::Nothing,
        Some("usage_error") => {
            let said = text(error, "message").unwrap_or_default();
            if said.contains(ON_BEHALF_OF) {
                Answer::Identity
            } else if said.starts_with("unknown command") {
                Answer::Unknown
            } else {
                Answer::Nothing
            }
        }
        Some(code) if JUDGED.contains(&code) => Answer::Judged,
        _ => Answer::Nothing,
    }
}

/// The words of every `fid` call, each of which has ended, and what it gave.
fn shim_calls(log: &[u8]) -> Result<Vec<(Vec<String>, Answer)>, String> {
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
        let answer = match record.get("json") {
            Some(CValue::Obj(envelope)) => judged(envelope),
            _ => Answer::Nothing,
        };
        out.push((words.collect::<Result<Vec<_>, _>>()?, answer));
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
