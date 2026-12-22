//! `fid mcp` over the in-process host (spec node `AUTO.MCP.MODES`). `fid-mcp` may link neither the
//! bus nor the store, so it asks for a project through [`HeadlessHost`], which [`AgentHost`] is.
//!
//! The port of the session is an `mcp` port of the agent that the command line names: it is never
//! `human`, reads the project with its own changes, and commits to its own branch only
//! (CONSTITUTION §3). Nothing an agent sends chooses the project, the branch or the principal.

use fid_bus_api::PrincipalKind;
use fid_mcp::modes::headless::{locked_by, HeadlessHost, Opened};
use fid_mcp::modes::{headless, stoppable, Access, EmbeddedSurface, ModeFailure, Options, EXIT_FAILED, EXIT_POLICY};
use fid_mcp::profiles::EXIT_USAGE;
use fid_mcp::session::McpTransport;
use fid_store::OpenMode;
use std::io::Write;
use std::process::ExitCode;

use crate::{HostError, HostTransport, InProcessHost, ProjectRef};

/// The help text of `fid mcp`.
pub const HELP: &str = "\
fid mcp: Model Context Protocol server for AI clients (AUTO.MCP), over standard input and output

USAGE:
    fid mcp [--headless] [--project root:<root id>/<path>] [--server <profile>] [--agent-name <name>]

OPTIONS:
    --headless         Serve a session in this process, with no window (the default)
    --project HANDLE   Open this project: for writing if its lock is free, else read-only.
                       Only a handle below an approved root, never a path
    --server PROFILE   The tools to offer: `core` (the default) or `inspect` (every domain)
    --agent-name NAME  Names the agent's branch, agent/<name>/<n> (default fid-mcp)
    --help             Print this help

An agent writes only to its own branch. Releases, sending data out and motion are never run for
it: at most it files a request that a person decides.
";

impl McpTransport for HostTransport {
    fn principal_kind(&self) -> PrincipalKind {
        HostTransport::principal_kind(self)
    }
}

/// Opens projects for a headless session with an in-process host.
#[derive(Debug)]
pub struct AgentHost(InProcessHost);

impl AgentHost {
    /// `host` has to have the port of the agent the session is for ([`InProcessHost::for_agent`]).
    pub fn new(host: InProcessHost) -> AgentHost {
        AgentHost(host)
    }
}

/// How the process ends for a project that did not open.
fn failure(e: &HostError) -> ModeFailure {
    let (code, exit) = match (e.code(), e.reason()) {
        ("policy", "bad_handle") => ("bad_handle", EXIT_USAGE),
        ("validation", "bad_branch_name" | "name") => ("invalid_agent_name", EXIT_USAGE),
        ("policy", reason) => (reason, EXIT_POLICY),
        (_, reason) => (reason, EXIT_FAILED),
    };
    ModeFailure::new(code, exit, &e.to_string())
}

impl HeadlessHost for AgentHost {
    type Transport = HostTransport;

    fn open(self, project: Option<&str>, agent: &str) -> Result<Opened<HostTransport>, ModeFailure> {
        let AgentHost(mut host) = self;
        let mut access = Access::Bus;
        if let Some(handle) = project {
            let handle = ProjectRef::Handle(handle.to_string());
            match host.open_project(handle.clone(), OpenMode::Write) {
                Ok(()) => {}
                Err(HostError::Store { code, holder, .. }) if code == "locked" => {
                    access = locked_by(holder.as_ref().map(|h| h.pid), holder.as_ref().map(|h| h.host.as_str()));
                    host.open_project(handle, OpenMode::Read).map_err(|e| failure(&e))?;
                }
                Err(e) if e.reason() == "bad_root" => {
                    access = Access::ReadOnly { reason: "it is below a root for reading only".to_string() };
                    host.open_project(handle, OpenMode::Read).map_err(|e| failure(&e))?;
                }
                Err(e) => return Err(failure(&e)),
            }
        }
        // A project that is only read gets no branch, so what its other branches hold does not matter.
        let branch_index = match (&access, host.next_agent_branch(agent)) {
            (_, Ok(n)) => n,
            (Access::ReadOnly { .. }, Err(_)) => 1,
            (Access::Bus, Err(e)) => return Err(failure(&e)),
        };
        Ok(Opened { transport: host.into_transport(), access, branch_index })
    }
}

/// The surface of the manifest in force, which is also that of the bus.
pub fn workspace_surface() -> Result<EmbeddedSurface, ModeFailure> {
    let internal = |e: &dyn std::fmt::Display| ModeFailure::new("embedded_manifest", 1, &e.to_string());
    let catalogue = fid_registry_build::workspace_catalogue().map_err(|e| internal(&e))?;
    let manifest = fid_registry_build::build_workspace(&catalogue).map_err(|e| internal(&e))?;
    EmbeddedSurface::new(&manifest.bytes)
}

/// `fid mcp` with the arguments after it. Whatever goes wrong before the session is one line on
/// standard error, with nothing on standard output, which belongs to the client.
pub fn run(args: &[String]) -> ExitCode {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{HELP}");
        return ExitCode::SUCCESS;
    }
    match serve(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "error: {e}");
            ExitCode::from(e.exit)
        }
    }
}

fn serve(args: &[String]) -> Result<(), ModeFailure> {
    let options = Options::parse(args)?;
    let surface = workspace_surface()?;
    // A usage error is reported before a project is looked for.
    surface.profile(options.server.as_deref())?;
    let io = |e: &dyn std::fmt::Display| ModeFailure::new("io_error", EXIT_FAILED, &e.to_string());
    let (input, stop) = stoppable(std::io::stdin()).map_err(|e| io(&e))?;
    // The first signal ends the session as the client would; a second one, while a call is still
    // running, ends the process. The operating system frees the lock then, and what was committed
    // stays whole.
    ctrlc::set_handler(move || {
        if !stop.stop() {
            std::process::exit(i32::from(EXIT_FAILED));
        }
    })
    .map_err(|e| io(&e))?;
    let host = InProcessHost::for_agent(&options.agent_name).map_err(|e| failure(&e))?;
    let _ = writeln!(std::io::stderr(), "fid mcp: headless mode");
    let mut stdout = std::io::stdout().lock();
    headless::run(AgentHost::new(host), &surface, &options, "flag", input, &mut stdout)
}
