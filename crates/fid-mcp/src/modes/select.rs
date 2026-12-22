//! Which mode `fid mcp` runs in (spec node `AUTO.MCP.MODES.SELECT`).
//!
//! A flag decides. Without one, a running app that can be reached gets a bridge, and if there is none
//! the setting [`APP_CLOSED_ACTION`] says what to do: a headless session, starting the app, or
//! nothing. That setting is an admin setting: an agent can neither change it nor ask for more than
//! the person allowed. `--project` names what a headless session opens, so it chooses that mode too.
//!
//! Starting an app is no command. The [`AppLauncher`] takes no arguments, so nothing an agent or a
//! client says can reach the app that way (REQ-006).

use super::bridge::{APP_UNREACHABLE, CONNECT_TIMEOUT};
use super::{ModeFailure, Options, EXIT_FAILED, EXIT_NOT_RUN};
use std::thread;
use std::time::{Duration, Instant};

/// The setting for when no app is running.
pub const APP_CLOSED_ACTION: &str = "mcp.app_closed_action";

/// What to do when no app is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppClosedAction {
    Headless,
    Launch,
    Refuse,
}

impl AppClosedAction {
    /// The action of a setting value. Anything else refuses.
    pub fn parse(value: &str) -> AppClosedAction {
        match value {
            "headless" => AppClosedAction::Headless,
            "launch" => AppClosedAction::Launch,
            _ => AppClosedAction::Refuse,
        }
    }
}

/// Finds a running app.
pub trait Probe {
    /// The connection to it.
    type App;

    /// Connects to an app within `timeout`. `app_unreachable`: there is none. Any other failure is
    /// one of an app that is there.
    fn probe(&mut self, timeout: Duration) -> Result<Self::App, ModeFailure>;
}

/// Starts the desktop app, without arguments.
pub trait AppLauncher {
    fn launch(&self) -> Result<(), String>;
}

/// How long the steps may take.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// To find an app with `--bridge`.
    pub bridge: Duration,
    /// To find one without a flag.
    pub probe: Duration,
    /// For an app that was started to answer.
    pub launch: Duration,
    /// Between two looks for it.
    pub every: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            bridge: CONNECT_TIMEOUT,
            probe: Duration::from_secs(2),
            launch: Duration::from_secs(30),
            every: Duration::from_millis(250),
        }
    }
}

/// The chosen mode and why, as the client is told it.
#[derive(Debug, PartialEq, Eq)]
pub enum ModeChoice<A> {
    Bridge { app: A, reason: &'static str },
    Headless { reason: &'static str },
}

impl<A> ModeChoice<A> {
    /// (mode, reason).
    pub fn describe(&self) -> (&'static str, &'static str) {
        match self {
            ModeChoice::Bridge { reason, .. } => ("bridge", reason),
            ModeChoice::Headless { reason } => ("headless", reason),
        }
    }
}

/// A flag or `--project` chose the mode.
pub const BY_FLAG: &str = "flag";
/// An app was running.
pub const APP_REACHABLE: &str = "app_reachable";
/// No app was running, and the setting said what to do.
pub const BY_SETTING: &str = "setting";

/// The way on for a person whose client found no app.
const WITHOUT_AN_APP: &str = "to work without one, start `fid mcp --project root:<root id>/<project>` \
                              (docs/cli/connect-an-agent.md)";

/// Chooses the mode (module documentation). `action` is read only when no app is running.
pub fn resolve_mode<P: Probe>(
    options: &Options,
    probe: &mut P,
    action: impl FnOnce() -> AppClosedAction,
    launcher: &dyn AppLauncher,
    limits: Limits,
) -> Result<ModeChoice<P::App>, ModeFailure> {
    if options.bridge && options.headless {
        return Err(ModeFailure::usage("mode_conflict", "--bridge and --headless exclude each other"));
    }
    if options.bridge {
        let app = probe.probe(limits.bridge).map_err(|e| match e.code == APP_UNREACHABLE {
            true => ModeFailure::new(&e.code, e.exit, &format!("{}; {WITHOUT_AN_APP}", e.detail)),
            false => e,
        })?;
        return Ok(ModeChoice::Bridge { app, reason: BY_FLAG });
    }
    if options.headless || options.project.is_some() {
        return Ok(ModeChoice::Headless { reason: BY_FLAG });
    }
    let gone = match probe.probe(limits.probe) {
        Ok(app) => return Ok(ModeChoice::Bridge { app, reason: APP_REACHABLE }),
        Err(e) if e.code == APP_UNREACHABLE => e,
        Err(e) => return Err(e),
    };
    match action() {
        AppClosedAction::Headless => Ok(ModeChoice::Headless { reason: BY_SETTING }),
        AppClosedAction::Refuse => Err(ModeFailure::new(
            APP_UNREACHABLE,
            EXIT_NOT_RUN,
            &format!("no app is running ({}); {WITHOUT_AN_APP}", gone.detail),
        )),
        AppClosedAction::Launch => {
            launcher.launch().map_err(|e| ModeFailure::new("app_launch_failed", EXIT_FAILED, &e))?;
            let start = Instant::now();
            loop {
                match probe.probe(limits.probe.min(limits.launch)) {
                    Ok(app) => return Ok(ModeChoice::Bridge { app, reason: BY_SETTING }),
                    Err(e) if e.code != APP_UNREACHABLE => return Err(e),
                    Err(_) if start.elapsed() >= limits.launch => {
                        let detail = "the app was started and did not answer in time";
                        return Err(ModeFailure::new("app_launch_timeout", EXIT_NOT_RUN, detail));
                    }
                    Err(_) => thread::sleep(limits.every),
                }
            }
        }
    }
}
