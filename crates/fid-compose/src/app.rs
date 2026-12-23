//! The control channel of an app over its open project (spec node `AUTO.CTRL.EXEC`): every
//! connection gets a session of its own on the bus the app itself uses.
//!
//! Such a session is the agent [`CLIENT`], over an `mcp` port, so the bus treats what comes in over
//! the channel as it does an MCP client: its commits go to an agent branch by default, it may do
//! whatever a person may, and the record names it as an agent (D-072). Motion, signing and what only the
//! administrator decides do not exist for it. No connection
//! becomes the person in front of the app, whatever that person has confirmed for their own session.
//!
//! The bus runs a command inside the send, so every session has a thread that does the sending
//! ([`WorkerTransport`]): the client hears at once that its call was accepted, and a call that waits
//! behind another can be cancelled. One that has begun runs to its end.

use fid_bus::port::{LocalBus, LocalPort, SessionHost};
use fid_bus::principal::{ClientId, SessionId};
use fid_bus_api::BusPort;
use fid_ctrl::{ExecHandler, ExecHost, ExecSession};
use fid_mcp::modes::worker::WorkerTransport;
use fid_surface::inproc::InProcTransport;
use fid_surface::jobs::{BusEvent, BusRequest, BusTransport, SendError, SystemKeySource};
use fid_types::PrincipalKind;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::HostError;

/// The agent name of every session of the control channel; their branches are `agent/ctrl/<n>`.
pub const CLIENT: &str = "ctrl";

/// Opens the sessions of the control channel on one project bus.
pub struct AppSessions {
    sessions: Arc<SessionHost>,
    bus: Arc<LocalBus>,
    opened: AtomicU64,
}

impl AppSessions {
    /// `sessions` is the session host of the app and `bus` that of its open project.
    pub fn new(sessions: Arc<SessionHost>, bus: Arc<LocalBus>) -> AppSessions {
        AppSessions { sessions, bus, opened: AtomicU64::new(0) }
    }

    fn port(&self) -> Result<LocalPort, String> {
        let number = self.opened.fetch_add(1, Ordering::Relaxed);
        let label = SessionId::new(&format!("ctrl/{number}")).map_err(|e| e.to_string())?;
        let client = ClientId::new(CLIENT).map_err(|e| e.to_string())?;
        self.sessions.open_agent(label, client, Arc::clone(&self.bus)).map_err(|e| e.reason().to_string())
    }
}

/// The handler of the app's control channel (`fid_ctrl::Server::start`), for the shipped commands.
pub fn control_handler(sessions: AppSessions) -> Result<ExecHandler, HostError> {
    let manifest = crate::mcp::workspace_manifest().map_err(HostError::Internal)?;
    let projection = fid_surface::project(&manifest).map_err(|e| HostError::Internal(format!("projection: {e}")))?;
    Ok(ExecHandler::new(Arc::new(sessions), projection))
}

impl ExecHost for AppSessions {
    fn open(&self) -> Result<Box<dyn ExecSession>, String> {
        let port = self.port()?;
        let kind = port.principal_kind();
        let bus = InProcTransport::new(Box::new(port), Box::new(SystemKeySource::new()));
        Ok(Box::new(Session { transport: WorkerTransport::new(bus).map_err(|e| e.to_string())?, kind }))
    }
}

struct Session {
    transport: WorkerTransport,
    kind: PrincipalKind,
}

impl BusTransport for Session {
    fn send(&mut self, request: &BusRequest) -> Result<(), SendError> {
        self.transport.send(request)
    }

    fn recv(&mut self) -> Option<BusEvent> {
        self.transport.recv()
    }
}

impl ExecSession for Session {
    fn principal_kind(&self) -> PrincipalKind {
        self.kind
    }
}
