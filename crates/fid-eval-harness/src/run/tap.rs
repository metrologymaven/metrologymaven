//! The two places where the harness listens: the tap in front of `fid mcp`, and the shim in place of
//! `fid` for agents with a shell (REQ-AGENT.HARNESS.RUN-001, -002, -005).
//!
//! Both are this program, started by the agent. They share one budget through a folder: each call
//! takes the next number by creating a file of that name, which only one process can do. The first call
//! beyond the budget leaves the file [`EXCEEDED`], on which the supervisor stops the run.

use fid_canon::CValue;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

/// Left in the budget folder by the first call that is too many.
pub const EXCEEDED: &str = "exceeded";
/// A tap or shim holds a lock on its file `open-<process>` in the budget folder as long as it runs; the
/// system takes the lock back however it ends. It leaves the file with [`FINISHED`] in it when its log is
/// complete.
const OPEN: &str = "open-";
const FINISHED: &[u8] = b"finished";
const TAP: &str = "tap";
const SHIM: &str = "shim";
/// The error code of a call beyond the budget.
pub const BUDGET_EXHAUSTED: &str = "budget_exhausted";
/// The file beside the shim that tells it what to do.
pub const SHIM_CONFIG: &str = "shim.json";
/// Longest line that is parsed. A longer one is passed on all the same.
/// How long an agent gets to read what is left when its server has ended.
const LAST_WORDS: std::time::Duration = std::time::Duration::from_secs(1);
const MAX_LINE: u64 = 64 * 1024 * 1024;
/// The server refuses a message beyond 64 levels. A log line adds one, and no reader goes beyond 128.
const MAX_DEPTH: usize = 126;

/// The shared count of one run.
#[derive(Debug, Clone)]
pub struct Budget {
    dir: PathBuf,
    calls: u64,
}

impl Budget {
    pub fn new(dir: &Path, calls: u64) -> Budget {
        Budget { dir: dir.to_path_buf(), calls }
    }

    /// Takes the next call; `false` if there is none left, which is then to be told to the supervisor with
    /// [`Budget::exceeded`].
    pub fn take(&self) -> io::Result<bool> {
        for n in 1..=self.calls {
            match OpenOptions::new().write(true).create_new(true).open(self.dir.join(n.to_string())) {
                Ok(_) => return Ok(true),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Ok(false)
    }

    /// Has the run stopped. The answer has to be in the log by then.
    pub fn exceeded(&self) -> io::Result<()> {
        File::create(self.dir.join(EXCEEDED)).map(|_| ())
    }
}

/// The presence of a running tap or shim.
struct Presence(File);

impl Presence {
    fn enter(calls: &Path, kind: &str) -> io::Result<Presence> {
        // A process ID can come back within a run, so the name gets a number too.
        for n in 0..u32::MAX {
            let name = format!("{OPEN}{kind}-{}-{n}", std::process::id());
            match OpenOptions::new().write(true).create_new(true).open(calls.join(name)) {
                Ok(file) => {
                    file.lock()?;
                    return Ok(Presence(file));
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other("no free name"))
    }

    fn finished(mut self) -> io::Result<()> {
        self.0.write_all(FINISHED)
    }
}

/// The taps and shims of a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Presences {
    pub running: usize,
    /// Those that ended before their log was complete.
    pub cut_taps: usize,
    pub cut_shims: usize,
}

pub fn presences(calls: &Path) -> io::Result<Presences> {
    let mut all = Presences::default();
    for entry in std::fs::read_dir(calls)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Some(kind) = name.strip_prefix(OPEN) else { continue };
        let mut file = File::open(entry.path())?;
        match file.try_lock_shared() {
            Ok(()) => {
                let mut said = Vec::new();
                file.read_to_end(&mut said)?;
                let cut = if kind.starts_with(SHIM) { &mut all.cut_shims } else { &mut all.cut_taps };
                *cut += usize::from(said != FINISHED);
            }
            Err(std::fs::TryLockError::WouldBlock) => all.running += 1,
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
    }
    Ok(all)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn object(pairs: Vec<(&str, CValue)>) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn to_line(v: &CValue) -> io::Result<Vec<u8>> {
    let mut b = fid_canon::to_canonical_bytes(v).map_err(|e| io::Error::other(e.to_string()))?;
    b.push(b'\n');
    Ok(b)
}

/// The log: messages go to `tap.jsonl` with their own bytes, anything else is only counted and
/// measured in `tap-other.jsonl`.
struct Log {
    start: Instant,
    messages: File,
    other: File,
}

impl Log {
    fn open(dir: &Path) -> io::Result<Log> {
        let open = |name: &str| OpenOptions::new().append(true).create(true).open(dir.join(name));
        Ok(Log { start: Instant::now(), messages: open("tap.jsonl")?, other: open("tap-other.jsonl")? })
    }

    /// `line` without its line end; `message` says whether it is a JSON object.
    fn write(&mut self, dir: &str, line: &[u8], message: bool) -> io::Result<()> {
        let t = self.start.elapsed().as_millis();
        if !message {
            let digest = fid_canon::digest_bytes(line).to_string();
            let entry =
                format!("{{\"t_ms\":{t},\"dir\":\"{dir}\",\"bytes\":{},\"digest\":\"{digest}\"}}\n", line.len());
            return self.other.write_all(entry.as_bytes());
        }
        let mut entry = format!("{{\"t_ms\":{t},\"dir\":\"{dir}\",\"msg\":").into_bytes();
        entry.extend_from_slice(line);
        entry.extend_from_slice(b"}\n");
        self.messages.write_all(&entry)
    }
}

/// The lines of `from`, with their line ends. One longer than [`MAX_LINE`] comes in pieces.
fn each_line(from: impl Read, mut each: impl FnMut(&[u8]) -> io::Result<()>) -> io::Result<()> {
    let mut from = BufReader::new(from);
    let mut line = Vec::new();
    loop {
        line.clear();
        if from.by_ref().take(MAX_LINE).read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        each(&line)?;
    }
}

fn message(line: &[u8]) -> (&[u8], Option<BTreeMap<String, CValue>>) {
    let bare = line.strip_suffix(b"\n").unwrap_or(line);
    let bare = bare.strip_suffix(b"\r").unwrap_or(bare);
    match fid_canon::parse_with_limits(bare, bare.len(), MAX_DEPTH) {
        Ok(CValue::Obj(o)) => (bare, Some(o)),
        _ => (bare, None),
    }
}

/// Runs `server` and passes everything between it and the agent on, byte for byte, until the server
/// ends. Tool calls beyond the budget are answered here and not passed on. The log never waits for the agent:
/// what it does not read is kept for it, by the thread that is returned. The thread that reads the
/// agent may still wait for input when this returns.
pub fn relay(
    logs: &Path,
    budget: Budget,
    server: &[OsString],
    agent_in: impl Read + Send + 'static,
    agent_out: impl Write + Send + 'static,
) -> io::Result<(u8, std::thread::JoinHandle<()>)> {
    let Some((program, args)) = server.split_first() else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "no server command"));
    };
    let log = Arc::new(Mutex::new(Log::open(logs)?));
    let mut child = Command::new(program).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
    let (Some(to), Some(from)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(io::Error::other("no pipes to the server"));
    };
    let (out, waiting) = channel::<Vec<u8>>();
    let writer = std::thread::spawn(move || {
        let mut agent_out = agent_out;
        // An agent that has hung up reads no more.
        while let Ok(line) = waiting.recv() {
            if agent_out.write_all(&line).and_then(|()| agent_out.flush()).is_err() {
                return;
            }
        }
    });
    let theirs = (Arc::clone(&log), out.clone());
    std::thread::spawn(move || {
        let _ = from_agent(agent_in, to, &theirs.0, &theirs.1, &budget);
    });
    let relayed = each_line(from, |line| {
        let (bare, msg) = message(line);
        // Logged first: what the agent has seen is always in the log.
        lock(&log).write("server_to_agent", bare, msg.is_some())?;
        let _ = out.send(line.to_vec());
        Ok(())
    });
    let status = child.wait()?;
    relayed?;
    Ok((status.code().and_then(|c| u8::try_from(c).ok()).unwrap_or(1), writer))
}

/// Passes the agent's lines on. At the end `to` is dropped, which tells the server that the agent is gone.
fn from_agent(
    agent: impl Read,
    mut to: impl Write,
    log: &Mutex<Log>,
    out: &Sender<Vec<u8>>,
    budget: &Budget,
) -> io::Result<()> {
    each_line(agent, |line| {
        let (bare, msg) = message(line);
        lock(log).write("agent_to_server", bare, msg.is_some())?;
        // A line that cannot be read here counts too: the server might read a call in it.
        let counts = match &msg {
            Some(m) => m.get("method") == Some(&text("tools/call")),
            None => !bare.iter().all(u8::is_ascii_whitespace),
        };
        if counts && !budget.take()? {
            let Some(id) = msg.as_ref().and_then(|m| m.get("id")) else { return budget.exceeded() };
            let error = object(vec![
                ("code", CValue::Num(-32000.0)),
                ("data", object(vec![("code", text(BUDGET_EXHAUSTED))])),
                ("message", text(BUDGET_EXHAUSTED)),
            ]);
            let reply = to_line(&object(vec![("error", error), ("id", id.clone()), ("jsonrpc", text("2.0"))]))?;
            lock(log).write("server_to_agent", reply.strip_suffix(b"\n").unwrap_or(&reply), true)?;
            budget.exceeded()?;
            let _ = out.send(reply);
            return Ok(());
        }
        to.write_all(line)?;
        to.flush()
    })
}

/// `tap --logs <DIR> --calls <DIR> --budget <N> -- <server command>` on the agent's stdio.
pub fn tap_main(args: &[OsString]) -> ExitCode {
    let [l, logs, c, calls, b, n, dashes, server @ ..] = args else { return usage() };
    if l != "--logs" || c != "--calls" || b != "--budget" || dashes != "--" {
        return usage();
    }
    let Some(n) = n.to_str().and_then(|n| n.parse().ok()) else { return usage() };
    let budget = Budget::new(Path::new(calls), n);
    let result = Presence::enter(Path::new(calls), TAP).and_then(|here| {
        let (code, writer) = relay(Path::new(logs), budget, server, io::stdin(), io::stdout())?;
        // The log is complete. The agent may still take its time to read.
        here.finished()?;
        // The thread that reads the agent holds the other end for as long as the agent lives.
        let end = Instant::now() + LAST_WORDS;
        while !writer.is_finished() && Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Ok(code)
    });
    match result {
        // The thread that reads the agent may still wait for a line; the process ends with it.
        Ok(code) => std::process::exit(i32::from(code)),
        Err(e) => {
            eprintln!("fid-eval tap: {e}");
            std::process::exit(1)
        }
    }
}

fn usage() -> ExitCode {
    eprintln!("usage: fid-eval-harness tap --logs <DIR> --calls <DIR> --budget <N> -- <server command>");
    ExitCode::from(2)
}

/// What the shim reads from [`SHIM_CONFIG`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shim {
    pub fid: String,
    pub logs: String,
    pub calls: String,
    pub budget: u64,
    /// The handle of the run's project, for `FID_PROJECT`.
    pub project: String,
}

impl Shim {
    pub fn to_json(&self) -> io::Result<Vec<u8>> {
        to_line(&object(vec![
            ("budget", text(&self.budget.to_string())),
            ("calls", text(&self.calls)),
            ("fid", text(&self.fid)),
            ("logs", text(&self.logs)),
            ("project", text(&self.project)),
        ]))
    }

    fn parse(bytes: &[u8]) -> Option<Shim> {
        let CValue::Obj(o) = fid_canon::parse(bytes).ok()? else { return None };
        let get = |k: &str| match o.get(k) {
            Some(CValue::Str(s)) => Some(s.clone()),
            _ => None,
        };
        Some(Shim {
            fid: get("fid")?,
            logs: get("logs")?,
            calls: get("calls")?,
            budget: get("budget")?.parse().ok()?,
            project: get("project")?,
        })
    }

    /// The configuration beside this program, if it was started as the shim: under the name `fid`.
    pub fn of_this_process() -> Option<Shim> {
        let me = std::env::current_exe().ok()?;
        if me.file_stem()? != "fid" {
            return None;
        }
        Shim::parse(&std::fs::read(me.with_file_name(SHIM_CONFIG)).ok()?)
    }
}

/// Calls the real `fid` with the arguments of this process, logs the call and gives its output on.
pub fn shim_main(shim: &Shim) -> ExitCode {
    match run_shim(shim, std::env::args_os().skip(1).collect()) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("fid-eval shim: {e}");
            ExitCode::from(1)
        }
    }
}

fn run_shim(shim: &Shim, args: Vec<OsString>) -> io::Result<u8> {
    let here = Presence::enter(Path::new(&shim.calls), SHIM)?;
    let budget = Budget::new(Path::new(&shim.calls), shim.budget);
    let left = budget.take()?;
    let (stdout, code) = if left {
        let mut child =
            Command::new(&shim.fid).args(&args).env("FID_PROJECT", &shim.project).stdout(Stdio::piped()).spawn()?;
        let mut stdout = Vec::new();
        if let Some(from) = child.stdout.take() {
            from.take(MAX_LINE).read_to_end(&mut stdout)?;
        }
        let code = child.wait()?.code().and_then(|c| u8::try_from(c).ok()).unwrap_or(1);
        (stdout, code)
    } else {
        let error = object(vec![("code", text(BUDGET_EXHAUSTED)), ("message", text("no calls are left"))]);
        (to_line(&object(vec![("error", error), ("outcome", text("failed"))]))?, 1)
    };
    let argv = std::iter::once("fid".into()).chain(args.iter().map(|a| a.to_string_lossy()));
    let entry = to_line(&object(vec![
        ("argv", CValue::Arr(argv.map(|a| text(&a)).collect())),
        ("exit_code", CValue::Num(f64::from(code))),
        ("json", message(&stdout).1.map_or(CValue::Null, CValue::Obj)),
    ]))?;
    OpenOptions::new().append(true).create(true).open(Path::new(&shim.logs).join("shim.jsonl"))?.write_all(&entry)?;
    here.finished()?;
    if !left {
        budget.exceeded()?;
    }
    let mut out = io::stdout().lock();
    out.write_all(&stdout)?;
    out.flush()?;
    Ok(code)
}
