//! Running the agent and stopping it, with everything it has started (REQ-AGENT.HARNESS.RUN-002, -003).
//!
//! The agent leads a process group of its own, and the group is ended as a whole. A process that leaves
//! the group on purpose gets away; an agent that may start programs of its own therefore needs a
//! container around the harness, which ends with the run.

use super::tap::{EXCEEDED, TAP_DONE};
use crate::record::StopReason;
use crate::LaunchPlan;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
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
}

/// Starts the agent and waits for its end, its time or its budget. `calls` is the budget folder; what
/// the agent prints goes to `agent-stdout.txt` and `agent-stderr.txt` in `logs`, up to the cap.
pub fn supervise(plan: &LaunchPlan, calls: &Path, logs: &Path) -> io::Result<Ended> {
    let mut command = plan.command();
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let start = Instant::now();
    let mut child = command.spawn()?;
    let readers = [
        child.stdout.take().map(|r| keep(r, &logs.join("agent-stdout.txt"), plan.limits.output_cap)),
        child.stderr.take().map(|r| keep(r, &logs.join("agent-stderr.txt"), plan.limits.output_cap)),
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
        let end = Instant::now() + GRACE;
        while tap_open(calls) && Instant::now() < end {
            std::thread::sleep(LOOK);
        }
    }
    end_group(&mut child);
    for reader in readers.into_iter().flatten() {
        let _ = reader?.join();
    }
    ended
}

/// A tap that has taken a call, or been started at all, and not said that it is done.
fn tap_open(calls: &Path) -> bool {
    calls.with_file_name("artifacts").join("tap.jsonl").exists() && !calls.join(TAP_DONE).exists()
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
            return Ok(Ended { stop, wall: start.elapsed() });
        }
        std::thread::sleep(LOOK);
    }
}

/// Ends the agent and everything in its group.
fn end_group(child: &mut Child) {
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
    // Nobody left to end is no error.
    let _ = kill.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    let _ = child.kill();
    let _ = child.wait();
}

type Reader = io::Result<std::thread::JoinHandle<()>>;

/// Keeps the first `cap` bytes of `from` in a file and reads the rest away.
fn keep(mut from: impl Read + Send + 'static, to: &Path, cap: usize) -> Reader {
    let mut file = File::create(to)?;
    Ok(std::thread::spawn(move || {
        let _ = io::copy(&mut from.by_ref().take(cap as u64), &mut file);
        let _ = io::copy(&mut from, &mut io::sink());
    }))
}
