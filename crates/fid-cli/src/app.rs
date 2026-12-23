//! The running app as the target of a command (`--app`, spec node `AUTO.CLI.TARGET.APP`).
//!
//! The command goes over one authenticated connection of the control channel, and nothing of it runs
//! in this process. **Who calls:** the app opens the session of an *agent* for every connection
//! (`AUTO.CTRL.EXEC`), so with `--app` a command is checked, shown and refused as one of an agent, and
//! what it changes goes to the branch of that session. The channel has no way to ask the person in
//! front of the app, so `--confirm-human` is refused with it and nothing is sent.

use crate::dispatch::{Channel, ChannelKind, TargetKind, TargetTransport};
use fid_canon::CValue;
use fid_ctrl::client::{self, ClientError, CtrlClient, Target};
use fid_surface::jobs::{BusEvent, BusRequest, BusTransport, SendError};
use fid_surface::roots::PrincipalKind;
use fid_surface::{Envelope, Outcome};
use fid_types::{CommandId, Digest};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// How long `--app` looks for an app and authenticates (REQ-002).
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// A session in the running app.
#[derive(Debug)]
pub struct AppTransport {
    client: CtrlClient,
}

/// Connects to the app that `target` finds. The app has to run the manifest of this program:
/// otherwise the command that was typed may be another one there. `Err` is the answer to `command`,
/// which was not run.
pub(crate) fn connect(
    target: Option<Target>,
    manifest: &Digest,
    command: &CommandId,
) -> Result<AppTransport, Box<Envelope>> {
    let not_run = |reason: &str, message: &str| {
        let fields = [("reason", reason), ("message", message)];
        let fields = fields.map(|(k, v)| (k.to_string(), CValue::Str(v.to_string())));
        let result = Some(CValue::Obj(BTreeMap::from(fields)));
        Box::new(Envelope { result, ..Envelope::bare(command.as_str(), Outcome::NotRun) })
    };
    let failed = |e: ClientError| not_run(e.code(), &e.to_string());
    let Some(target) = target else {
        return Err(not_run("app_not_found", "no app is known: its runtime directory is not configured"));
    };
    let start = Instant::now();
    let timeout = target.timeout.min(CONNECT_TIMEOUT);
    let mut client = client::connect(&Target { timeout, ..target }).map_err(failed)?;
    let left = timeout.saturating_sub(start.elapsed()).max(Duration::from_millis(100));
    let theirs = client.manifest_digest(left).map_err(failed)?;
    if theirs.as_deref() != Some(manifest.as_str()) {
        let theirs = theirs.as_deref().unwrap_or("a manifest it does not tell");
        let message = format!("the app runs {theirs}, and this fid was built with {manifest}; use the fid of the app");
        return Err(not_run("manifest_mismatch", &message));
    }
    Ok(AppTransport { client })
}

impl BusTransport for AppTransport {
    fn send(&mut self, request: &BusRequest) -> Result<(), SendError> {
        self.client.send(request)
    }

    fn recv(&mut self) -> Option<BusEvent> {
        self.client.recv()
    }
}

impl TargetTransport for AppTransport {
    fn kind(&self) -> TargetKind {
        TargetKind::App
    }

    /// The app authenticated this program by its token. It tells neither the identity nor the session
    /// it opened, only which app it is.
    fn channel(&self) -> Channel {
        let session = self.client.discovery().instance_id.clone();
        Channel { kind: ChannelKind::Control, identity: String::new(), session }
    }

    fn principal_kind(&self) -> PrincipalKind {
        PrincipalKind::Agent
    }
}
