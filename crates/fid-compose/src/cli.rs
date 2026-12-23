//! The targets of the `fid` command line over the in-process host (spec node
//! `AUTO.CLI.TARGET.HEADLESS`). `fid-cli` may link neither the bus nor the store, so it asks for
//! a project, a confirmation and a session through [`Connector`], which [`HostConnector`] is.

use std::collections::BTreeSet;
use std::fmt::Display;

use fid_bus_api::{ApiError, PortKind};
use fid_canon::CValue;
use fid_cli::dispatch::{Advice, Channel, ChannelKind, TargetKind, TargetTransport};
use fid_cli::target::{Connector, Holder, OpenError, OpenMode, ProjectRef};
use fid_cli::tree::{emit, parse_tree, CliTree};
use fid_surface::jobs::{BusEvent, BusRequest, BusTransport, SendError};
use fid_surface::project_noun;
use fid_surface::roots::PrincipalKind;
use fid_types::CommandId;

use crate::{host, HostError, HostTransport, InProcessHost};

/// The command tree of the `fid` program: the manifest in force, which is also that of the bus
/// ([`crate::Composition::workspace`]), as the command line sees it.
pub fn workspace_tree() -> Result<CliTree, HostError> {
    tree_of(None)
}

/// The part of [`workspace_tree`] that a call with these arguments needs: the commands of the noun that it
/// names, else all of them, as for the help of the program or for a word that is no noun.
pub fn workspace_tree_for(args: &[String]) -> Result<CliTree, HostError> {
    if let Some(noun) = args.first().filter(|a| !a.starts_with('-')) {
        let tree = tree_of(Some(noun))?;
        if !tree.domains.is_empty() {
            return Ok(tree);
        }
    }
    tree_of(None)
}

fn tree_of(noun: Option<&str>) -> Result<CliTree, HostError> {
    let failed = |what: &str, e: &dyn Display| HostError::Internal(format!("{what}: {e}"));
    let catalogue = fid_registry_build::workspace_catalogue().map_err(|e| failed("catalogue", &e))?;
    let manifest = fid_registry_build::build_workspace(&catalogue).map_err(|e| failed("manifest", &e))?;
    let projection = project_noun(&manifest.bytes, noun).map_err(|e| failed("projection", &e))?;
    let file = emit(&projection).map_err(|e| failed("command tree", &e))?;
    let mut tree = parse_tree(&file.bytes).map_err(|e| failed("command tree", &e))?;
    for (id, _) in crate::unwired_list() {
        tree.not_available.insert(CommandId::parse(&id).map_err(|e| failed("command tree", &e))?);
    }
    tree.with_result_schemas(&manifest.bytes).map_err(|e| failed("command tree", &e))
}

/// The parameter schema of a command in the manifest in force.
pub fn workspace_params(command: &CommandId) -> Option<CValue> {
    let catalogue = fid_registry_build::workspace_catalogue().ok()?;
    let manifest = fid_registry_build::build_workspace(&catalogue).ok()?;
    let CValue::Obj(mut o) = fid_canon::parse(&manifest.bytes).ok()? else { return None };
    let Some(CValue::Arr(commands)) = o.remove("commands") else { return None };
    commands.into_iter().find_map(|c| {
        let CValue::Obj(mut c) = c else { return None };
        let same = c.get("id") == Some(&CValue::Str(command.name().to_string()))
            && c.get("major") == Some(&CValue::Num(f64::from(command.major())));
        same.then(|| c.remove("params_schema")).flatten()
    })
}

/// The session of one `fid` process, before a target is chosen.
#[derive(Debug)]
pub struct HostConnector {
    host: InProcessHost,
    /// The majors that run without a project, as `name@major`.
    free: BTreeSet<String>,
    advice: Advice,
}

impl HostConnector {
    pub fn new(host: InProcessHost) -> Result<HostConnector, HostError> {
        let free = host.runs_without_project()?;
        let advice = host.advice();
        Ok(HostConnector { host: host.reading_damaged(), free, advice })
    }
}

/// The surfaces' name of a principal kind. One arm per kind and no wildcard.
fn surface_kind(kind: fid_types::PrincipalKind) -> PrincipalKind {
    match kind {
        fid_types::PrincipalKind::Human => PrincipalKind::Human,
        fid_types::PrincipalKind::Agent => PrincipalKind::Agent,
        fid_types::PrincipalKind::Script => PrincipalKind::Script,
        fid_types::PrincipalKind::Service => PrincipalKind::Service,
        fid_types::PrincipalKind::Device => PrincipalKind::Device,
        fid_types::PrincipalKind::System => PrincipalKind::System,
    }
}

impl Connector for HostConnector {
    fn principal_kind(&self) -> PrincipalKind {
        surface_kind(self.host.principal_kind())
    }

    fn confirm_human(&mut self) -> Result<(), ApiError> {
        // Nobody is asked to confirm what cannot run; the reason is the answer.
        self.host.check_running()?;
        self.host.confirm_human()
    }

    fn read_damaged(&mut self) {
        self.host.reading_the_rest();
    }

    fn accept_loss(&mut self) {
        self.host.accepting_a_loss();
    }

    fn runs_without_project(&self, command: &CommandId) -> bool {
        self.free.contains(command.as_str())
    }

    fn open(mut self: Box<Self>, project: ProjectRef, mode: OpenMode) -> Result<Box<dyn TargetTransport>, OpenError> {
        // Every call then gets the reason, and the settings can be read also when a project is named.
        if self.host.is_stopped() {
            return Ok(self.without_project());
        }
        let project = match project {
            ProjectRef::Handle(handle) => host::ProjectRef::Handle(handle),
            // A person types a path as seen from the folder they are in.
            ProjectRef::RawPath(path) => match std::path::absolute(&path) {
                Ok(path) => host::ProjectRef::RawPath(path),
                Err(e) => return Err(OpenError::Store { code: "bad_path".to_owned(), detail: e.to_string() }),
            },
        };
        let mode = match mode {
            OpenMode::Read => fid_store::OpenMode::Read,
            OpenMode::Write => fid_store::OpenMode::Write,
        };
        self.host.open_project(project, mode).map_err(open_error)?;
        Ok(Box::new(Session { transport: self.host.into_transport(), kind: TargetKind::Headless, advice: self.advice }))
    }

    fn open_settings(self: Box<Self>) -> Result<Box<dyn TargetTransport>, OpenError> {
        if self.host.is_stopped() {
            return Ok(self.without_project());
        }
        let transport = self.host.into_settings_transport().map_err(open_error)?;
        Ok(Box::new(Session { transport, kind: TargetKind::None, advice: self.advice }))
    }

    fn advice(&self) -> Advice {
        self.advice.clone()
    }

    fn app(&self) -> Option<fid_ctrl::client::Target> {
        crate::mcp::app_target()
    }

    fn without_project(self: Box<Self>) -> Box<dyn TargetTransport> {
        Box::new(Session { transport: self.host.into_transport(), kind: TargetKind::None, advice: self.advice })
    }
}

/// When the holder took the lock, in UTC to the second.
pub(crate) fn since(h: &fid_store::layout::LockInfo) -> String {
    fid_journal::stream::format_utc(std::time::Duration::from_secs(h.started)).replace(".000000000Z", "Z")
}

fn holder_of(h: fid_store::layout::LockInfo) -> Holder {
    Holder { pid: h.pid, since: since(&h), host: h.host }
}

fn open_error(e: HostError) -> OpenError {
    match e {
        HostError::Bus(e) => OpenError::Bus(e),
        HostError::Store { code, holder, advice, .. } if code == "locked" || advice.is_some() => {
            OpenError::Locked { holder: holder.map(holder_of), advice }
        }
        HostError::Store { code, detail, .. } => OpenError::Store { code, detail },
        HostError::Internal(detail) => OpenError::Store { code: "internal".to_owned(), detail },
    }
}

/// An open target. Dropping it closes the port and then releases the project and its lock.
struct Session {
    transport: HostTransport,
    kind: TargetKind,
    advice: Advice,
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Err(e) = self.transport.close() {
            // The commands are committed; only the checkpoint is missing (D-077).
            eprintln!("warning: the journal has no checkpoint for this session: {e}");
        }
    }
}

impl BusTransport for Session {
    fn send(&mut self, request: &BusRequest) -> Result<(), SendError> {
        self.transport.send(request)
    }

    fn recv(&mut self) -> Option<BusEvent> {
        self.transport.recv()
    }
}

impl TargetTransport for Session {
    fn kind(&self) -> TargetKind {
        self.kind
    }

    fn channel(&self) -> Channel {
        let channel = self.transport.channel();
        let kind = match channel.kind {
            PortKind::Cli => ChannelKind::Cli,
            // None of these is a `cli` channel, so the command line sends nothing on them.
            PortKind::Python | PortKind::Control | PortKind::Mcp | PortKind::Gui => ChannelKind::Control,
        };
        Channel { kind, identity: channel.identity, session: channel.session }
    }

    fn principal_kind(&self) -> PrincipalKind {
        surface_kind(self.transport.principal_kind())
    }

    fn advice(&self) -> Advice {
        self.advice.clone()
    }

    fn take_warnings(&mut self) -> Vec<String> {
        self.transport.take_warnings()
    }
}
