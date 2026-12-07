//! [`ShellBus`]: the **only** engine handle held by `fid-shell` (`REQ-VIZ.SHELL.DOCK.HOST-001`,
//! `AC-3`, `AC-6`, `CONSTITUTION C3`).
//!
//! Wraps `Box<dyn fid_bus_api::BusPort>` and converts every [`ApiReply`] to a canonical
//! [`fid_surface::Envelope`] via [`fid_surface::inproc::envelope_for`]. No engine mutation API is
//! linked or reachable from `fid-shell`'s shipped dependencies (`lint-allowlist.toml` `[surfaces]`).

use crate::error::ShellError;
use fid_bus_api::{ApiError, ApiReply, BusCall, BusPort, ChannelInfo, PrincipalKind};
use fid_canon::CValue;
use fid_surface::inproc::envelope_for;
use fid_surface::{project, Envelope, Projection};
use fid_types::{CommandId, Digest, SideEffect};

/// Single bus client handle owned by the shell (`REQ-VIZ.SHELL.DOCK.HOST-001`).
pub struct ShellBus {
    port: Box<dyn BusPort>,
    manifest: Option<Projection>,
    submitted: Vec<CommandId>,
    last_committed_head: Option<Digest>,
}

impl std::fmt::Debug for ShellBus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellBus")
            .field("channel", &self.port.channel())
            .field("principal_kind", &self.port.principal_kind())
            .field("has_manifest", &self.manifest.is_some())
            .field("submitted_count", &self.submitted.len())
            .field("last_committed_head", &self.last_committed_head)
            .finish()
    }
}

impl ShellBus {
    /// Creates a [`ShellBus`] over an injected [`BusPort`].
    pub fn new(port: Box<dyn BusPort>) -> Self {
        Self { port, manifest: None, submitted: Vec::new(), last_committed_head: None }
    }

    /// Verifies and attaches a canonical Registry Manifest (`CORE.REG.MAN`) via
    /// `fid_surface::project` (zero `fid-registry` dependency!).
    pub fn with_manifest_bytes(mut self, manifest_bytes: &[u8]) -> Result<Self, ShellError> {
        let projection = project(manifest_bytes).map_err(|e| ShellError::Data(format!("invalid manifest: {e}")))?;
        self.manifest = Some(projection);
        Ok(self)
    }

    /// Attaches an already-verified [`Projection`].
    pub fn with_projection(mut self, projection: Projection) -> Self {
        self.manifest = Some(projection);
        self
    }

    /// Channel descriptor assigned by `CORE.BUS`.
    pub fn channel(&self) -> ChannelInfo {
        self.port.channel()
    }

    /// Current principal kind derived by `CORE.BUS` for this channel.
    pub fn principal_kind(&self) -> PrincipalKind {
        self.port.principal_kind()
    }

    /// Requests human presence confirmation through the bus port.
    pub fn confirm_human(&mut self) -> Result<(), ApiError> {
        self.port.confirm_human()
    }

    /// Currently loaded Registry Manifest projection, if any.
    pub fn manifest(&self) -> Option<&Projection> {
        self.manifest.as_ref()
    }

    /// Chronological list of command IDs submitted through this handle.
    pub fn submitted_commands(&self) -> &[CommandId] {
        &self.submitted
    }

    /// Latest committed journal entry digest observed from `ApiReply::Committed`
    /// (feeds Wave 1 `VIZ.SHELL.DOCK.STATBAR` 1-frame journal head refresh).
    pub fn last_committed_head(&self) -> Option<&Digest> {
        self.last_committed_head.as_ref()
    }

    /// Submits a registry command through [`BusPort::call`] and returns its canonical
    /// [`fid_surface::Envelope`] (including `D-035` hidden-command normalization).
    pub fn submit(&mut self, command: CommandId, params: CValue) -> Envelope {
        let call = BusCall { command: command.clone(), params, dry_run: false };
        let reply = self.port.call(&call);
        if let ApiReply::Committed { entry, .. } = &reply {
            self.last_committed_head = Some(*entry);
        }
        self.submitted.push(command.clone());
        envelope_for(&command, &reply)
    }

    /// Submits a dry-run registry command (`dry_run: true`).
    pub fn submit_dry_run(&mut self, command: CommandId, params: CValue) -> Envelope {
        let call = BusCall { command: command.clone(), params, dry_run: true };
        let reply = self.port.call(&call);
        self.submitted.push(command.clone());
        envelope_for(&command, &reply)
    }

    /// Executes a read-only `R0` query (`REQ-VIZ.SHELL.DOCK.HOST-001`).
    ///
    /// Fails closed with [`ShellError::QueryMutated`] when:
    /// 1. the loaded manifest declares `command` with `side_effect != SideEffect::R0` (refused
    ///    locally without touching the port), OR
    /// 2. the port returns [`ApiReply::Committed`].
    pub fn query(&mut self, command: CommandId, params: CValue) -> Result<Envelope, ShellError> {
        if let Some(proj) = &self.manifest {
            if let Some(def) = proj.commands.iter().find(|c| c.command_id == command) {
                if def.side_effect != SideEffect::R0 {
                    return Err(ShellError::QueryMutated {
                        command: command.as_str().to_string(),
                        reason: format!("manifest declares side_effect={}, expected R0", def.side_effect.as_str()),
                    });
                }
            }
        }

        let call = BusCall { command: command.clone(), params, dry_run: false };
        let reply = self.port.call(&call);
        if let ApiReply::Committed { entry, .. } = &reply {
            self.last_committed_head = Some(*entry);
            return Err(ShellError::QueryMutated {
                command: command.as_str().to_string(),
                reason: format!("port returned Committed({}) for R0 query", entry.as_str()),
            });
        }
        self.submitted.push(command.clone());
        Ok(envelope_for(&command, &reply))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fid_bus_api::PortKind;
    use fid_surface::Outcome;

    struct StubPort {
        commit_reply: bool,
    }

    impl BusPort for StubPort {
        fn channel(&self) -> ChannelInfo {
            ChannelInfo { kind: PortKind::Cli, identity: "user:test".to_string(), session: "test".to_string() }
        }
        fn principal_kind(&self) -> PrincipalKind {
            PrincipalKind::Human
        }
        fn confirm_human(&mut self) -> Result<(), ApiError> {
            Ok(())
        }
        fn call(&mut self, _call: &BusCall) -> ApiReply {
            if self.commit_reply {
                ApiReply::Committed { entry: Digest::from_bytes([0xAB; 32]), result: Some(CValue::Null) }
            } else {
                ApiReply::Computed { result: Some(CValue::Null) }
            }
        }
    }

    #[test]
    fn query_fails_closed_on_committed_reply_and_submit_tracks_head() -> Result<(), ShellError> {
        let cmd = CommandId::parse("demo.cmd@1").map_err(|e| ShellError::Data(e.to_string()))?;
        let mut bus = ShellBus::new(Box::new(StubPort { commit_reply: true }));
        let err = bus.query(cmd.clone(), CValue::Obj(std::collections::BTreeMap::new()));
        assert!(matches!(err, Err(ShellError::QueryMutated { .. })));

        let env = bus.submit(cmd.clone(), CValue::Obj(std::collections::BTreeMap::new()));
        assert_eq!(env.outcome, Outcome::Committed);
        assert_eq!(bus.last_committed_head(), Some(&Digest::from_bytes([0xAB; 32])));
        assert_eq!(bus.submitted_commands(), &[cmd]);
        Ok(())
    }
}
