//! `fid mcp` over the in-process host (spec node `AUTO.MCP.MODES`). `fid-mcp` may link neither the
//! bus nor the store, so it asks for a project through [`HeadlessHost`], which [`AgentHost`] is.
//!
//! The port of the session is an `mcp` port of the agent that the command line names: it is never
//! `human`, reads the project with its own changes, and commits to its own branch only
//! (CONSTITUTION §3). Nothing an agent sends chooses the project, the branch or the principal.

use fid_bus_api::PrincipalKind;
use fid_canon::CValue;
use fid_cli::ctrl::{RUNTIME_DIR_ENV, TOKEN_FILE_ENV};
use fid_ctrl::client::Target;
use fid_mcp::modes::bridge::{self, BridgeTransport, CONNECT_TIMEOUT};
use fid_mcp::modes::headless::{locked_by, HeadlessHost, Holder, Opened};
use fid_mcp::modes::select::{
    resolve_mode, AppClosedAction, AppLauncher, Limits, ModeChoice, Probe, APP_CLOSED_ACTION,
};
use fid_mcp::modes::{headless, stoppable, Access, EmbeddedSurface, ModeFailure, Options, EXIT_FAILED, EXIT_POLICY};
use fid_mcp::profiles::EXIT_USAGE;
use fid_mcp::session::McpTransport;
use fid_mcp::watch::ClientWatch;
use fid_store::settings::{
    resolve as resolve_settings, user_config_dir, FileStore, Scope, SettingWarning, SettingsRegistry, Sources,
    WarningReason,
};
use fid_store::OpenMode;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use crate::{HostError, HostTransport, InProcessHost, ProjectRef};

/// The help text of `fid mcp`.
pub const HELP: &str = "\
fid mcp: Model Context Protocol server for AI clients (AUTO.MCP), over standard input and output

USAGE:
    fid mcp [--project root:<root id>/<path>] [--server <profile>] [--agent-name <name>]
    fid mcp --bridge [--server <profile>]

How to connect an AI client, step by step: docs/cli/connect-an-agent.md

OPTIONS:
    --project HANDLE   Serve this project from this process, with no window: for writing if its
                       lock is free, else read-only. Only a handle below an approved root, never
                       a path
    --headless         Serve from this process, also without a project
    --bridge           Act in the running app
    --server PROFILE   The tools to offer: `core` (the default) or `inspect` (every domain)
    --tools WHICH      What clients of MCP 2026-07-28 see: `all` tools of the profile (the default;
                       the client picks what its model sees) or the `front-door` only
    --agent-name NAME  Names the agent's branch, agent/<name>/<n> (default fid-mcp)
    --help             Print this help

Without --project, --headless or --bridge, the running app is used if there is one, and otherwise
the admin setting mcp.app_closed_action says what to do: headless, launch or refuse (the default).

An agent writes to a branch of its own. Every tool says what it does, and your AI client decides
what it asks you. Some commands of this version still refuse an agent and say so. No tool moves a
machine.
";

/// What an agent is told of a project that is damaged or has lost its end. Its answers cannot say it.
const DAMAGED: &str =
    "The project of this session is damaged. Only its history can be read, and a list of it may lack \
entries without saying so: do not take it for complete. journal.verify_chain@1 names what is damaged. Tell the person \
who started you.";
/// What an agent is told of a project whose last changes are lost with the log of its database.
const LOG_LOST: &str = "The last changes of the project of this session are lost: a file in its folder was missing \
when it was opened. What is there is sound. Tell the person who started you before you change anything; `fid mcp` has \
written on its standard error how the file can be put back.";

impl McpTransport for HostTransport {
    fn running_call(&self) -> Option<std::sync::Arc<dyn fid_mcp::modes::worker::RunningCall>> {
        Some(std::sync::Arc::new(self.control()))
    }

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
        AgentHost(host.reading_damaged())
    }
}

/// How the process ends for a project that did not open, with what to do about it.
fn not_opened(e: &HostError, handle: &str) -> ModeFailure {
    const CREATE: &str = "`fid project create-project --target root:<root id>/<new name> --label <name>` creates one in an export folder";
    let told = failure(e);
    let (code, way_on) = match (e.code(), e.reason()) {
        ("precondition", "false") if told.detail.ends_with("the approved root is not available") => {
            let root = handle.split('/').next().unwrap_or(handle);
            let way_on = "is its drive connected, and may you open it? If it has moved, an administrator has to approve the new place";
            ("root_missing", format!("the folder that is approved as {root} cannot be reached; {way_on}"))
        }
        ("precondition", "false") if told.detail.contains(", cannot be reached. Is its drive connected") => {
            ("root_missing", "`fid settings list-folders` shows the allowed folders".to_string())
        }
        ("precondition", "false") => ("not_a_project", format!("{handle} is no project that can be opened; {CREATE}")),
        ("policy", "bad_handle") => ("bad_handle", "write --project root:<root id>/<project>".to_string()),
        ("policy", "bad_root") if told.detail.contains(" is not configured; approved roots: ") => {
            let root = handle.split('/').next().unwrap_or(handle);
            ("bad_root", format!("{root} is no allowed folder; `fid settings list-folders` shows them"))
        }
        _ => return told,
    };
    ModeFailure::new(code, told.exit, &format!("{} ({way_on})", told.detail))
}

/// How the process ends for an error of the host.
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
        if let Some(name) = project {
            let failure = |e: &HostError| not_opened(e, name);
            let handle = ProjectRef::Handle(name.to_string());
            match host.open_project(handle.clone(), OpenMode::Write) {
                Ok(()) => {}
                Err(HostError::Store { code, holder, .. }) if code == "locked" => {
                    let holder = holder.map(|h| Holder { pid: h.pid, since: crate::cli::since(&h), host: h.host });
                    access = locked_by(holder.as_ref());
                    host.open_project(handle, OpenMode::Read).map_err(|e| failure(&e))?;
                }
                Err(e) if e.reason() == "bad_root" => {
                    access = Access::ReadOnly { reason: "it is below a root for reading only".to_string() };
                    host.open_project(handle, OpenMode::Read).map_err(|e| failure(&e))?;
                }
                // An agent may look at the history of a damaged project and say what is damaged.
                Err(e) if e.code() == "internal" || e.code() == "chain_invalid" => {
                    host.open_project(handle, OpenMode::Read).map_err(|_| failure(&e))?;
                    access = Access::ReadOnly { reason: e.to_string() };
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
        let transport = host.into_transport();
        // However it was opened: also below a root for reading, or while somebody else has it open.
        let notice = match transport.is_unreadable() {
            true => Some(DAMAGED),
            false => transport.log_lost().then_some(LOG_LOST),
        };
        // Standard output belongs to the client, and an answer has no place for what a person has to know.
        for warning in transport.take_warnings() {
            eprintln!("warning: {}", warning.replace(char::is_control, " "));
        }
        Ok(Opened { transport, access, branch_index, notice })
    }
}

/// The bytes of the manifest in force, which is also that of the bus.
pub(crate) fn workspace_manifest() -> Result<Vec<u8>, String> {
    let catalogue = fid_registry_build::workspace_catalogue().map_err(|e| e.to_string())?;
    Ok(fid_registry_build::build_workspace(&catalogue).map_err(|e| e.to_string())?.bytes)
}

/// The surface of the manifest in force.
pub fn workspace_surface() -> Result<EmbeddedSurface, ModeFailure> {
    EmbeddedSurface::new(&workspace_manifest().map_err(|e| ModeFailure::new("embedded_manifest", 1, &e))?)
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

/// Where a running app announces itself, as `fid ctrl` is told it: until the platform fixes the
/// locations, both have to be in the environment.
pub(crate) fn app_target() -> Option<Target> {
    let path = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    Some(Target {
        runtime_dir: path(RUNTIME_DIR_ENV)?,
        token_path: path(TOKEN_FILE_ENV)?,
        instance_id: None,
        timeout: CONNECT_TIMEOUT,
    })
}

/// [`workspace_surface`] without the commands that have no handler yet ([`crate::UNWIRED`]).
pub fn served_surface() -> Result<EmbeddedSurface, ModeFailure> {
    let mut surface = workspace_surface()?;
    let unwired = crate::unwired_list().into_iter().map(|(id, _)| fid_types::CommandId::parse(&id));
    let unwired =
        unwired.collect::<Result<_, _>>().map_err(|e| ModeFailure::new("embedded_manifest", 1, &e.to_string()))?;
    surface.leave_out(&unwired);
    let elsewhere = crate::folders::WRITES.iter().chain(&crate::lifecycle::OTHER_PROJECTS);
    let elsewhere = elsewhere.map(|id| fid_types::CommandId::parse(id));
    let elsewhere =
        elsewhere.collect::<Result<_, _>>().map_err(|e| ModeFailure::new("embedded_manifest", 1, &e.to_string()))?;
    surface.write_elsewhere(elsewhere);
    Ok(surface)
}

/// Finds the app of [`app_target`] that runs the manifest of this program.
struct AppProbe<'a>(Option<Target>, &'a EmbeddedSurface);

impl Probe for AppProbe<'_> {
    type App = BridgeTransport;

    fn probe(&mut self, timeout: Duration) -> Result<BridgeTransport, ModeFailure> {
        bridge::connect(self.0.as_ref(), self.1, timeout)
    }
}

/// No platform says yet where the desktop app is installed.
struct NoLauncher;

impl AppLauncher for NoLauncher {
    fn launch(&self) -> Result<(), String> {
        Err("where the desktop app is installed is not configured; start it yourself".to_string())
    }
}

/// The value of [`APP_CLOSED_ACTION`] in the settings `sources`. A file that cannot be read refuses, as
/// does a value that is not valid, whatever the other file says (D-101, point 3).
pub fn app_closed_action(sources: &Sources<'_>) -> AppClosedAction {
    explained_action(sources).0
}

/// [`app_closed_action`], and what in the settings files was not used for it. A stored value is never
/// repeated there.
fn explained_action(sources: &Sources<'_>) -> (AppClosedAction, Vec<String>) {
    let registry = match SettingsRegistry::build(&fid_bus::policy::mcp::mcp_settings()) {
        Ok(registry) => registry,
        Err(e) => return (AppClosedAction::Refuse, e.iter().map(ToString::to_string).collect()),
    };
    let (values, warnings) = resolve_settings(&registry, sources, |d| d.key() == APP_CLOSED_ACTION);
    let action = match values.into_iter().find(|v| v.key == APP_CLOSED_ACTION).map(|v| v.value) {
        Some(CValue::Str(value)) => AppClosedAction::parse(&value),
        _ => AppClosedAction::Refuse,
    };
    // The settings of the other areas are unknown to this registry; they are no matter of this command.
    let ours = |w: &SettingWarning| match w.key.as_deref() {
        Some(key) => key == APP_CLOSED_ACTION,
        None => w.reason == WarningReason::Unreadable,
    };
    let reasons: Vec<String> = warnings.into_iter().filter(ours).map(|w| w.to_string()).collect();
    (if reasons.is_empty() { action } else { AppClosedAction::Refuse }, reasons)
}

/// [`app_closed_action`] of the settings files of this user and machine. Tells on standard error why
/// a file or a value of them does not count.
fn configured_action() -> AppClosedAction {
    let env = |k: &str| std::env::var_os(k);
    let os = std::env::consts::OS;
    let user = user_config_dir(os, env)
        .ok_or_else(|| "the folder of the user settings is unknown".to_string())
        .and_then(|path| FileStore::new(Scope::User, path).map_err(|e| e.to_string()));
    let (action, reasons) = action_of(user, FileStore::machine().map_err(|e| e.to_string()));
    for reason in reasons {
        let _ = writeln!(std::io::stderr(), "fid mcp: {reason}");
    }
    action
}

/// The action of two settings files. Machine settings that others than an administrator can change say
/// nothing (D-101), so they refuse, as does every file that cannot be used.
fn action_of(user: Result<FileStore, String>, machine: Result<FileStore, String>) -> (AppClosedAction, Vec<String>) {
    match (user, machine) {
        (Ok(user), Ok(machine)) => explained_action(&Sources { project: None, user: &user, machine: &machine }),
        (user, machine) => (AppClosedAction::Refuse, user.err().into_iter().chain(machine.err()).collect()),
    }
}

fn serve(args: &[String]) -> Result<(), ModeFailure> {
    let options = Options { watch: ClientWatch::stdout(), ..Options::parse(args)? };
    let target = app_target();
    // The two long parts of the start need nothing of each other. The host is made ahead only where no app can be used.
    let ahead = (options.headless || target.is_none()).then(|| std::thread::spawn(crate::host::shipped));
    let surface = served_surface()?;
    crate::leftover::check();
    // A usage error is reported before an app or a project is looked for.
    surface.profile(options.server.as_deref())?;
    let mut probe = AppProbe(target, &surface);
    let choice = resolve_mode(&options, &mut probe, configured_action, &NoLauncher, Limits::default())?;
    let (mode, reason) = choice.describe();
    let _ = writeln!(std::io::stderr(), "fid mcp: {mode} mode ({reason})");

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
    let mut stdout = std::io::stdout().lock();
    match choice {
        ModeChoice::Bridge { app, reason } => bridge::run(app, &surface, &options, reason, input, &mut stdout),
        ModeChoice::Headless { reason } => {
            let made = match ahead.map(std::thread::JoinHandle::join) {
                Some(Ok(made)) => made,
                Some(Err(_)) => return Err(io(&"the composition of the program panicked")),
                None => crate::host::shipped(),
            };
            let made = made.map_err(|e| failure(&e))?;
            let host = InProcessHost::for_agent_over(&options.agent_name, made).map_err(|e| failure(&e))?;
            headless::run(AgentHost::new(host), &surface, &options, reason, input, &mut stdout)
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// D-101: a refused machine file refuses, whatever the user's file says, and its reason is told.
    #[test]
    fn a_refused_settings_file_refuses_and_says_why() {
        let dir = std::env::temp_dir().join(format!("fid-compose-mcp-action-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("user.json");
        let values = r#"{"format":"fid-settings/1","values":{"mcp.app_closed_action":"headless"}}"#;
        std::fs::write(&file, values).unwrap();
        let store = |scope, path: PathBuf| FileStore::new(scope, path).map_err(|e| e.to_string());
        let user = || store(Scope::User, file.clone());

        let machine = store(Scope::Machine, dir.join("none.json"));
        assert_eq!(action_of(user(), machine), (AppClosedAction::Headless, vec![]));

        // Nor does the user's file decide beside a machine file that has the setting, which is no machine rule.
        let wrong = dir.join("machine.json");
        std::fs::write(&wrong, values).unwrap();
        let (action, reasons) = action_of(user(), store(Scope::Machine, wrong));
        assert_eq!(action, AppClosedAction::Refuse);
        assert_eq!(reasons, ["setting mcp.app_closed_action in scope machine: scope_not_allowed"]);

        let path = PathBuf::from("/etc/fid/settings.json");
        let why = fid_store::settings::MachineSettingsRefused::NotOnlyAdministrators(path).to_string();
        assert_eq!(action_of(user(), Err(why.clone())), (AppClosedAction::Refuse, vec![why.clone()]));
        let both = action_of(Err("no folder".into()), Err(why.clone()));
        assert_eq!(both, (AppClosedAction::Refuse, vec!["no folder".to_string(), why]));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
