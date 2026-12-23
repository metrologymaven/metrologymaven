//! Bridge mode: the tools act in a running app (spec node `AUTO.MCP.MODES.BRIDGE`).
//!
//! Every call goes over one authenticated connection of the control channel (`AUTO.CTRL.CLIENT`),
//! and this process runs none itself. Before the client sees any tool, the app has to answer within
//! [`CONNECT_TIMEOUT`] and run the same manifest as this program: a tool list that does not fit the
//! app would promise commands it does not have.
//!
//! When the connection drops, the session answers the calls that are under way with what is certain
//! (`not_run` or `no_reply`, REQ-AUTO.SURF-007) and ends. It never connects again by itself: the app
//! may be another one by then.

use super::{run_session, Access, EmbeddedSurface, ModeFailure, ModeTransport, Options, EXIT_FAILED, EXIT_NOT_RUN};
use crate::session::McpTransport;
use fid_ctrl::client::{self, CtrlClient, Target};
use fid_surface::jobs::{BusEvent, BusRequest, BusTransport, SendError};
use fid_types::PrincipalKind;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

/// How long `fid mcp --bridge` looks for an app.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// The app closes a connection that is silent for five minutes, so one that is open says something
/// after this long.
const KEEP_ALIVE: Duration = Duration::from_secs(60);

/// The code of a failure to reach an app.
pub const APP_UNREACHABLE: &str = "app_unreachable";

/// The transport of a bridge: the connection to the app.
#[derive(Debug)]
pub struct BridgeTransport {
    client: CtrlClient,
    /// When the connection was last used.
    used: Instant,
}

impl BusTransport for BridgeTransport {
    fn send(&mut self, request: &BusRequest) -> Result<(), SendError> {
        self.used = Instant::now();
        self.client.send(request)
    }

    fn recv(&mut self) -> Option<BusEvent> {
        let event = self.client.recv();
        if event.is_some() {
            self.used = Instant::now();
        } else if self.used.elapsed() >= KEEP_ALIVE && !self.client.is_closed() {
            self.used = Instant::now();
            // An app that does not answer is gone or stuck; the connection says so by itself.
            let _ = self.client.ping(CONNECT_TIMEOUT);
        }
        event
    }
}

impl McpTransport for BridgeTransport {
    /// The app opens an agent's session for every connection (`AUTO.CTRL.EXEC`), and has no other.
    fn principal_kind(&self) -> PrincipalKind {
        PrincipalKind::Agent
    }

    fn is_disconnected(&self) -> bool {
        self.client.is_closed()
    }

    fn watched(&self) -> bool {
        true
    }
}

/// Connects to the app that `target` finds within `timeout`, and checks that it runs the manifest of
/// `surface`. `None`: this computer does not say where apps announce themselves.
pub fn connect(
    target: Option<&Target>,
    surface: &EmbeddedSurface,
    timeout: Duration,
) -> Result<BridgeTransport, ModeFailure> {
    let unreachable = |why: &str| ModeFailure::new(APP_UNREACHABLE, EXIT_NOT_RUN, why);
    let start = Instant::now();
    let target = target.ok_or_else(|| unreachable("no app is known: its runtime directory is not configured"))?;
    let target = Target { timeout, ..target.clone() };
    let mut client = client::connect(&target).map_err(|e| unreachable(&format!("{}: {e}", e.code())))?;
    let left = timeout.saturating_sub(start.elapsed()).max(Duration::from_millis(100));
    let theirs = client.manifest_digest(left).map_err(|e| unreachable(&format!("{}: {e}", e.code())))?;
    let ours = surface.manifest_digest();
    if theirs.as_deref() != Some(ours) {
        let theirs = theirs.as_deref().unwrap_or("a manifest it does not tell");
        let detail = format!("the app runs {theirs}, and fid mcp was built with {ours}; use the fid of the app");
        return Err(ModeFailure::new("manifest_mismatch", EXIT_FAILED, &detail));
    }
    Ok(BridgeTransport { client, used: Instant::now() })
}

/// Runs one session over the connection `app`. `reason` says why the mode was chosen.
pub fn run<R, W>(
    app: BridgeTransport,
    surface: &EmbeddedSurface,
    options: &Options,
    reason: &str,
    input: R,
    output: &mut W,
) -> Result<(), ModeFailure>
where
    R: Read + Send + 'static,
    W: Write,
{
    let profile = surface.profile(options.server.as_deref())?;
    let transport = ModeTransport::new(app, Access::Bus, surface, &profile);
    // The app names the branch of its session; what is not known here is not told.
    run_session(surface, options, transport, None, ("bridge", reason, None), input, output)
}
