//! Headless mode: a session in this process, with no window (spec node `AUTO.MCP.MODES.HEADLESS`).
//!
//! A surface never opens a project or links the bus, so the composition root does both behind
//! [`HeadlessHost`]. It takes the write lock if that is free, and otherwise opens the project
//! read-only and says who holds the lock. The lock lives in the transport, which the session drops
//! when it ends, whatever ended it.

use super::worker::WorkerTransport;
use super::{run_session, shown, Access, EmbeddedSurface, ModeFailure, ModeTransport, Options, EXIT_FAILED};
use crate::session::McpTransport;
use fid_surface::jobs::MAX_WAIT;
use std::io::{Read, Write};

/// What the client of a session without a project is told. The project of a session is fixed when it starts:
/// `project.open_project@1` checks a project and leaves none open here.
pub const NO_PROJECT: &str = "No project is open in this session, so a command on a project answers `no project \
open`. That is fixed for the session: project_open_project only checks a project and does not change it. Tell the person who started you to add `--project root:<root id>/<project>` to \
the arguments of `fid mcp`; docs/cli/connect-an-agent.md shows the steps.";

/// What the composition root opened for a session.
#[derive(Debug)]
pub struct Opened<T> {
    /// Reaches the bus as the agent. Dropping it releases the project and its lock.
    pub transport: T,
    pub access: Access,
    /// The `<n>` of `agent/<client>/<n>`, the branch that the first commit of the session creates.
    pub branch_index: u64,
    /// What the client should know of the project before its first call, and tell its person. A text of the program,
    /// so nothing of a project gets into it (REQ-AUTO.MCP.SESS-019).
    pub notice: Option<&'static str>,
}

/// Opens the project of a headless session.
pub trait HeadlessHost {
    type Transport: McpTransport;

    /// Opens `project`, a well formed handle, or no project, for the agent called `agent`.
    fn open(self, project: Option<&str>, agent: &str) -> Result<Opened<Self::Transport>, ModeFailure>;
}

/// The process that has a project open for writing, as its lock record names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    pub pid: u32,
    pub host: String,
    /// When it took the lock, in UTC.
    pub since: String,
}

/// The access of a session whose project another process has open for writing.
pub fn locked_by(holder: Option<&Holder>) -> Access {
    let reason = match holder {
        Some(Holder { pid, host, since }) => {
            format!("process {pid} on {} holds its write lock since {}", shown(host), shown(since))
        }
        None => "another process holds its write lock and has not recorded which it is".to_string(),
    };
    Access::ReadOnly { reason }
}

/// Runs one headless session over `input` and `output`. `reason` says why the mode was chosen. The
/// profile is checked before the project is opened, and both before anything is written.
pub fn run<H, R, W>(
    host: H,
    surface: &EmbeddedSurface,
    options: &Options,
    reason: &str,
    input: R,
    output: &mut W,
) -> Result<(), ModeFailure>
where
    H: HeadlessHost,
    H::Transport: Send + 'static,
    R: Read + Send + 'static,
    W: Write,
{
    let profile = surface.profile(options.server.as_deref())?;
    if let Some(project) = &options.project {
        super::check_project(project)?;
    }
    let opened = host.open(options.project.as_deref(), &options.agent_name)?;
    if opened.branch_index == 0 {
        return Err(ModeFailure::new("invalid_config", EXIT_FAILED, "the host named no branch for the agent"));
    }
    let bus = WorkerTransport::new(opened.transport)
        .map_err(|e| ModeFailure::new("io_error", EXIT_FAILED, &format!("the bus thread: {e}")))?;
    // A bus in this process cannot get lost, so a long command is waited for. The client can cancel.
    let transport = ModeTransport::new(bus, opened.access, surface, &profile).with_call_timeout(MAX_WAIT);
    let notice = if options.project.is_none() { Some(NO_PROJECT) } else { opened.notice };
    run_session(surface, options, transport, Some(opened.branch_index), ("headless", reason, notice), input, output)
}
