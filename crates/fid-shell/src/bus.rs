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
use std::sync::Arc;

/// Maximum chronological command IDs retained in [`ShellBus::submitted_commands`].
pub const MAX_SUBMITTED_HISTORY: usize = 4_096;

/// Single bus client handle owned by the shell (`REQ-VIZ.SHELL.DOCK.HOST-001`).
pub struct ShellBus {
    port: Box<dyn BusPort>,
    manifest: Option<Arc<Projection>>,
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
        self.manifest = Some(Arc::new(projection));
        Ok(self)
    }

    /// Attaches an already-verified [`Projection`].
    pub fn with_projection(mut self, projection: Projection) -> Self {
        self.manifest = Some(Arc::new(projection));
        self
    }

    /// Attaches a shared, already-verified [`Projection`] without cloning command definitions.
    pub fn with_shared_projection(mut self, projection: Arc<Projection>) -> Self {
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
        self.manifest.as_deref()
    }

    /// Chronological list of command IDs dispatched through this handle (capped at
    /// [`MAX_SUBMITTED_HISTORY`], dropping oldest entries when full).
    pub fn submitted_commands(&self) -> &[CommandId] {
        &self.submitted
    }

    /// Latest committed journal entry digest observed from `ApiReply::Committed`
    /// (feeds Wave 1 `VIZ.SHELL.DOCK.STATBAR` 1-frame journal head refresh).
    pub fn last_committed_head(&self) -> Option<&Digest> {
        self.last_committed_head.as_ref()
    }

    fn record_submitted(&mut self, command: CommandId) {
        if self.submitted.len() >= MAX_SUBMITTED_HISTORY {
            let excess = self.submitted.len() + 1 - MAX_SUBMITTED_HISTORY;
            self.submitted.drain(0..excess);
        }
        self.submitted.push(command);
    }

    /// Submits a registry command through [`BusPort::call`] and returns its canonical
    /// [`fid_surface::Envelope`] (including `D-035` hidden-command normalization).
    pub fn submit(&mut self, command: CommandId, params: CValue) -> Envelope {
        let call = BusCall { command: command.clone(), params, dry_run: false };
        let reply = self.port.call(&call);
        if let ApiReply::Committed { entry, .. } = &reply {
            self.last_committed_head = Some(*entry);
        }
        self.record_submitted(command.clone());
        envelope_for(&command, &reply)
    }

    /// Submits a dry-run registry command (`dry_run: true`).
    pub fn submit_dry_run(&mut self, command: CommandId, params: CValue) -> Envelope {
        let call = BusCall { command: command.clone(), params, dry_run: true };
        let reply = self.port.call(&call);
        self.record_submitted(command.clone());
        envelope_for(&command, &reply)
    }

    /// Executes a read-only `R0` query (`REQ-VIZ.SHELL.DOCK.HOST-001`).
    ///
    /// Fails closed with [`ShellError::QueryMutated`] when:
    /// 1. a manifest is loaded and `command` is absent from it or declares
    ///    `side_effect != SideEffect::R0` (refused locally without touching the port), OR
    /// 2. the port returns [`ApiReply::Committed`], [`ApiReply::RequestFiled`], or
    ///    [`ApiReply::DryRun`].
    pub fn query(&mut self, command: CommandId, params: CValue) -> Result<Envelope, ShellError> {
        if let Some(proj) = &self.manifest {
            let Some(def) = proj.commands.iter().find(|c| c.command_id == command) else {
                return Err(ShellError::QueryMutated {
                    command: command.as_str().to_string(),
                    reason: "command is absent from loaded manifest; cannot verify R0".to_string(),
                });
            };
            if def.side_effect != SideEffect::R0 {
                return Err(ShellError::QueryMutated {
                    command: command.as_str().to_string(),
                    reason: format!("manifest declares side_effect={}, expected R0", def.side_effect.as_str()),
                });
            }
        }

        let call = BusCall { command: command.clone(), params, dry_run: false };
        let reply = self.port.call(&call);
        self.record_submitted(command.clone());
        match &reply {
            ApiReply::Computed { .. } | ApiReply::Failed(_) => Ok(envelope_for(&command, &reply)),
            ApiReply::Committed { entry, .. } => {
                self.last_committed_head = Some(*entry);
                Err(ShellError::QueryMutated {
                    command: command.as_str().to_string(),
                    reason: format!("port returned Committed({}) for R0 query", entry.as_str()),
                })
            }
            ApiReply::RequestFiled { request_id } => Err(ShellError::QueryMutated {
                command: command.as_str().to_string(),
                reason: format!("port returned RequestFiled({request_id}) for R0 query"),
            }),
            ApiReply::DryRun { .. } => Err(ShellError::QueryMutated {
                command: command.as_str().to_string(),
                reason: "port returned DryRun for R0 query".to_string(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fid_bus_api::PortKind;
    use fid_surface::{DocText, McpProjection, Outcome, SurfaceProjection};
    use fid_types::Determinism;
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[derive(Clone)]
    enum StubReplyKind {
        Computed,
        Committed,
        RequestFiled,
        DryRun,
    }

    struct StubPort {
        kind: StubReplyKind,
        calls: Arc<AtomicUsize>,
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
            self.calls.fetch_add(1, Ordering::SeqCst);
            match self.kind {
                StubReplyKind::Computed => ApiReply::Computed { result: Some(CValue::Null) },
                StubReplyKind::Committed => {
                    ApiReply::Committed { entry: Digest::from_bytes([0xAB; 32]), result: Some(CValue::Null) }
                }
                StubReplyKind::RequestFiled => ApiReply::RequestFiled { request_id: "req-1".to_string() },
                StubReplyKind::DryRun => ApiReply::DryRun { result: CValue::Null },
            }
        }
    }

    fn make_projection(cmd: &CommandId, side_effect: SideEffect) -> Projection {
        Projection {
            manifest_digest: Digest::from_bytes([0x11; 32]),
            commands: vec![SurfaceProjection {
                command_id: cmd.clone(),
                major: 1,
                cli_path: vec!["demo".to_string(), "cmd".to_string()],
                mcp_name: "demo_cmd".to_string(),
                py_module: "demo".to_string(),
                py_name: "cmd".to_string(),
                mcp_projection: McpProjection::Exposed,
                side_effect,
                determinism: Determinism::D0,
                human_only: false,
                params: Vec::new(),
                result: "object".to_string(),
                long_running: false,
                dry_run: false,
                help: DocText { title: "Demo".to_string(), description: "Demo".to_string() },
                effects: Vec::new(),
                exposure: vec!["gui".to_string()],
                lifecycle: Some("active".to_string()),
                nested_path_like: false,
                command_digest: Digest::from_bytes([0x22; 32]),
            }],
        }
    }

    #[test]
    fn query_fails_closed_on_committed_reply_and_submit_tracks_head() -> Result<(), ShellError> {
        let cmd = CommandId::parse("demo.cmd@1").map_err(|e| ShellError::Data(e.to_string()))?;
        let calls = Arc::new(AtomicUsize::new(0));
        let mut bus = ShellBus::new(Box::new(StubPort { kind: StubReplyKind::Committed, calls: Arc::clone(&calls) }));
        let err = bus.query(cmd.clone(), CValue::Obj(BTreeMap::new()));
        assert!(matches!(err, Err(ShellError::QueryMutated { .. })));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let env = bus.submit(cmd.clone(), CValue::Obj(BTreeMap::new()));
        assert_eq!(env.outcome, Outcome::Committed);
        assert_eq!(bus.last_committed_head(), Some(&Digest::from_bytes([0xAB; 32])));
        assert_eq!(bus.submitted_commands(), &[cmd.clone(), cmd]);
        Ok(())
    }

    #[test]
    fn query_rejects_unlisted_manifest_command_pre_port_with_zero_calls() -> Result<(), ShellError> {
        let listed = CommandId::parse("demo.listed@1").map_err(|e| ShellError::Data(e.to_string()))?;
        let unlisted = CommandId::parse("demo.unlisted@1").map_err(|e| ShellError::Data(e.to_string()))?;
        let calls = Arc::new(AtomicUsize::new(0));
        let mut bus = ShellBus::new(Box::new(StubPort { kind: StubReplyKind::Computed, calls: Arc::clone(&calls) }))
            .with_projection(make_projection(&listed, SideEffect::R0));

        let err = bus.query(unlisted, CValue::Obj(BTreeMap::new()));
        assert!(matches!(err, Err(ShellError::QueryMutated { .. })));
        assert_eq!(calls.load(Ordering::SeqCst), 0, "unlisted command must never reach port");
        assert!(bus.submitted_commands().is_empty());

        let ok = bus.query(listed.clone(), CValue::Obj(BTreeMap::new()))?;
        assert_eq!(ok.outcome, Outcome::Computed);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(bus.submitted_commands(), &[listed]);
        Ok(())
    }

    #[test]
    fn query_rejects_request_filed_and_dry_run_replies_and_records_dispatch() -> Result<(), ShellError> {
        let cmd = CommandId::parse("demo.cmd@1").map_err(|e| ShellError::Data(e.to_string()))?;

        let req_calls = Arc::new(AtomicUsize::new(0));
        let mut req_bus =
            ShellBus::new(Box::new(StubPort { kind: StubReplyKind::RequestFiled, calls: Arc::clone(&req_calls) }));
        let err = req_bus.query(cmd.clone(), CValue::Obj(BTreeMap::new()));
        assert!(matches!(err, Err(ShellError::QueryMutated { .. })));
        assert_eq!(req_calls.load(Ordering::SeqCst), 1);
        assert_eq!(req_bus.submitted_commands(), std::slice::from_ref(&cmd));

        let dry_calls = Arc::new(AtomicUsize::new(0));
        let mut dry_bus =
            ShellBus::new(Box::new(StubPort { kind: StubReplyKind::DryRun, calls: Arc::clone(&dry_calls) }));
        let err = dry_bus.query(cmd.clone(), CValue::Obj(BTreeMap::new()));
        assert!(matches!(err, Err(ShellError::QueryMutated { .. })));
        assert_eq!(dry_calls.load(Ordering::SeqCst), 1);
        assert_eq!(dry_bus.submitted_commands(), &[cmd]);
        Ok(())
    }

    #[test]
    fn submitted_history_is_bounded_at_max_submitted_history() -> Result<(), ShellError> {
        let first = CommandId::parse("demo.first@1").map_err(|e| ShellError::Data(e.to_string()))?;
        let next = CommandId::parse("demo.next@1").map_err(|e| ShellError::Data(e.to_string()))?;
        let last = CommandId::parse("demo.last@1").map_err(|e| ShellError::Data(e.to_string()))?;
        let calls = Arc::new(AtomicUsize::new(0));
        let mut bus = ShellBus::new(Box::new(StubPort { kind: StubReplyKind::Computed, calls }));

        let _ = bus.submit(first.clone(), CValue::Obj(BTreeMap::new()));
        for _ in 0..MAX_SUBMITTED_HISTORY {
            let _ = bus.submit(next.clone(), CValue::Obj(BTreeMap::new()));
        }
        let _ = bus.submit(last.clone(), CValue::Obj(BTreeMap::new()));

        assert_eq!(bus.submitted_commands().len(), MAX_SUBMITTED_HISTORY);
        assert_eq!(bus.submitted_commands().first(), Some(&next));
        assert_eq!(bus.submitted_commands().last(), Some(&last));
        assert!(!bus.submitted_commands().contains(&first));
        Ok(())
    }

    #[test]
    fn with_shared_projection_enforces_r0_and_exposes_manifest() -> Result<(), ShellError> {
        let r0_cmd = CommandId::parse("demo.read@1").map_err(|e| ShellError::Data(e.to_string()))?;
        let unlisted = CommandId::parse("demo.other@1").map_err(|e| ShellError::Data(e.to_string()))?;
        let shared = Arc::new(make_projection(&r0_cmd, SideEffect::R0));
        let calls = Arc::new(AtomicUsize::new(0));
        let mut bus = ShellBus::new(Box::new(StubPort { kind: StubReplyKind::Computed, calls: Arc::clone(&calls) }))
            .with_shared_projection(Arc::clone(&shared));

        assert_eq!(bus.manifest().map(|p| p.manifest_digest), Some(shared.manifest_digest));
        let rejected = bus.query(unlisted, CValue::Obj(BTreeMap::new()));
        assert!(matches!(rejected, Err(ShellError::QueryMutated { .. })));
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        let env = bus.query(r0_cmd.clone(), CValue::Obj(BTreeMap::new()))?;
        assert_eq!(env.outcome, Outcome::Computed);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(bus.submitted_commands(), &[r0_cmd]);
        Ok(())
    }
}
