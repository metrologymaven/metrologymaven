//! Running the agent and stopping it, with everything it has started (REQ-AGENT.HARNESS.RUN-002, -003).
//!
//! The agent leads a process group of its own, and the group is ended as a whole. A process that leaves
//! the group on purpose gets away, but nothing waits for it. If it is a server of the run that does not
//! end with the agent either, the run fails: the project could still change. An agent that may start programs of its own therefore needs a
//! container around the harness, which ends with the run.

use super::tap::{presences, EXCEEDED};
use crate::record::StopReason;
use crate::LaunchPlan;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const LOOK: Duration = Duration::from_millis(20);
/// How long the server gets to end by itself after the agent.
const GRACE: Duration = Duration::from_secs(5);
/// How long the agent gets to read that its budget is used up.
const LAST_ANSWER: Duration = Duration::from_millis(200);

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ended {
    pub stop: StopReason,
    pub wall: Duration,
    /// Taps and shims that had ended with an incomplete log before the harness ended anything.
    pub cut: usize,
}

/// Starts the agent and waits for its end, its time or its budget. `calls` is the budget folder; what
/// the agent prints goes to `agent-stdout.txt` and `agent-stderr.txt` in `logs`, up to the cap.
pub fn supervise(plan: &LaunchPlan, calls: &Path, logs: &Path) -> io::Result<Ended> {
    let mut command = plan.command();
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let start = Instant::now();
    let mut child = command.spawn()?;
    let closed = Arc::new(AtomicBool::new(false));
    let readers = [
        child.stdout.take().map(|r| keep(r, &logs.join("agent-stdout.txt"), plan.limits.output_cap, &closed)),
        child.stderr.take().map(|r| keep(r, &logs.join("agent-stderr.txt"), plan.limits.output_cap, &closed)),
    ];
    if let (Some(mut to), Some(prompt)) = (child.stdin.take(), plan.stdin.clone()) {
        // An agent that does not read its prompt must not hold the harness up.
        std::thread::spawn(move || to.write_all(&prompt));
    }
    let ended = watch(&mut child, plan.limits.wall_time, start, calls);
    if matches!(ended, Ok(Ended { stop: StopReason::ToolCalls, .. })) {
        std::thread::sleep(LAST_ANSWER);
    }
    // The server ends when its input does; whatever is still there after that is ended.
    if matches!(ended, Ok(Ended { stop: StopReason::AgentExit, .. })) {
        still_running(calls)?;
    }
    // Before anything is killed here: later it could not be told who cut a log off.
    let (_, cut) = presences(calls)?;
    end_group(&mut child)?;
    // One that left the group ends with the agent's side of its pipe. Until then the project may change.
    if still_running(calls)? > 0 {
        return Err(io::Error::other("a server that the agent started is still running"));
    }
    // A process that left the group may hold the agent's output open for as long as it likes.
    let end = Instant::now() + GRACE;
    for reader in readers.into_iter().flatten() {
        let reader = reader?;
        while !reader.is_finished() && Instant::now() < end {
            std::thread::sleep(LOOK);
        }
    }
    closed.store(true, Ordering::Release);
    ended.map(|e| Ended { cut, ..e })
}

/// Waits for the taps and shims, but not longer than [`GRACE`]; says how many are left.
fn still_running(calls: &Path) -> io::Result<usize> {
    let end = Instant::now() + GRACE;
    loop {
        let (running, _) = presences(calls)?;
        if running == 0 || Instant::now() >= end {
            return Ok(running);
        }
        std::thread::sleep(LOOK);
    }
}

fn watch(child: &mut Child, wall: Duration, start: Instant, calls: &Path) -> io::Result<Ended> {
    loop {
        // The budget first: an agent that ends because of it did not end by itself.
        let stop = if calls.join(EXCEEDED).exists() {
            Some(StopReason::ToolCalls)
        } else if child.try_wait()?.is_some() {
            // It may have gone over its budget with its last breath.
            Some(if calls.join(EXCEEDED).exists() { StopReason::ToolCalls } else { StopReason::AgentExit })
        } else if start.elapsed() >= wall {
            Some(StopReason::WallTime)
        } else {
            None
        };
        if let Some(stop) = stop {
            return Ok(Ended { stop, wall: start.elapsed(), cut: 0 });
        }
        std::thread::sleep(LOOK);
    }
}

/// Ends the agent and everything in its group.
fn end_group(child: &mut Child) -> io::Result<()> {
    let id = child.id().to_string();
    // The standard library cannot signal a group, and this workspace has no `unsafe`.
    let mut kill = if cfg!(windows) {
        let mut c = Command::new("taskkill");
        c.args(["/T", "/F", "/PID", &id]);
        c
    } else {
        let mut c = Command::new("kill");
        c.args(["-KILL", "--", &format!("-{id}")]);
        c
    };
    // Nobody left to end is no error; that the program cannot be started is one.
    let ended = kill.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    let _ = child.kill();
    let _ = child.wait();
    ended.map(|_| ())
}

type Reader = io::Result<std::thread::JoinHandle<()>>;

/// Keeps the first `cap` bytes of `from` in a file and reads the rest away. Nothing is written any more once
/// `closed` is set: by then the file has been counted among the artifacts of the run.
fn keep(mut from: impl Read + Send + 'static, to: &Path, cap: usize, closed: &Arc<AtomicBool>) -> Reader {
    let mut file = File::create(to)?;
    let closed = Arc::clone(closed);
    Ok(std::thread::spawn(move || {
        let (mut left, mut part) = (cap, [0u8; 8192]);
        while let Ok(n) = from.read(&mut part) {
            if n == 0 || closed.load(Ordering::Acquire) {
                return;
            }
            let keep = part.get(..n.min(left)).unwrap_or_default();
            if file.write_all(keep).is_err() {
                return;
            }
            left -= keep.len();
        }
    }))
}

/// Runs `command` like [`Command::output`], but not longer than `time`.
pub fn output(command: &mut Command, time: Duration) -> io::Result<Output> {
    let mut child = command.stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let mut from = child.stdout.take().ok_or_else(|| io::Error::other("no pipe"))?;
    let reader = std::thread::spawn(move || {
        let mut all = Vec::new();
        from.read_to_end(&mut all).map(|_| all)
    });
    let end = Instant::now() + time;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(io::ErrorKind::TimedOut, "no answer in time"));
        }
        std::thread::sleep(LOOK);
    };
    let stdout = reader.join().map_err(|_| io::Error::other("the reader ended early"))??;
    Ok(Output { status, stdout, stderr: Vec::new() })
}
