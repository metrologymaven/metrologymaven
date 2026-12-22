//! Stage 3 and Stage 6 egress and permit orchestration for [`crate::pipeline::Bus`]
//! (`CORE.BUS.PIPE.STAGE`, `CORE.BUS.POL.EGRESS`, `D-059`).

use super::{BusEnv, Call, Invocation};
use crate::error::{BusError, CancelledReason, Detail, InternalReason, PolicyReason};
use crate::handler::{
    own_entry, run_stage_extended, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, Ran,
    StateView, ValidParams,
};
use crate::policy::egress::{
    authorise as authorise_egress_policy, issue_handshake_permit, issue_permit, permits_network, ApprovalDialog,
    Cleared, Destinations, DestinationsSource, EgressApproval, EgressDecision, EgressSender, HostEndpoint,
    OwnedTransports, PermitScope, SendParams, Sent, SEND_COMMAND,
};
use crate::policy::projection::{authorise as authorise_projection_call, is_mcp_channel};
use crate::principal::{Principal, PrincipalKind, UpgradeClock};
use crate::sub_runs::{Runner, SubRuns};
use crate::validate::{CommandTable, Validated};
use fid_journal::EntryTime;
use fid_registry::{CommandDef, Network};
use fid_store::cas::BlobStore;
use fid_types::SideEffect;
use std::cell::Cell;
use std::fmt;
use std::sync::Arc;

/// Startup-only egress configuration attached to a [`crate::pipeline::Bus`] via
/// [`crate::pipeline::Bus::set_egress`] (`CORE.BUS.POL.EGRESS` obligations).
pub struct EgressConfig {
    /// Content-addressed blob store holding staged artifacts.
    pub store: Arc<BlobStore>,
    /// Administrator-configured egress destinations, re-read at authorise and send time.
    pub destinations: Arc<dyn DestinationsSource>,
    /// Transports for `network_root` and `https` destinations.
    pub transports: OwnedTransports,
    /// Optional human approval dialog attached once at startup (never supplied per call).
    pub approval_dialog: Option<Arc<dyn ApprovalDialog>>,
}

impl fmt::Debug for EgressConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EgressConfig")
            .field("transports", &self.transports)
            .field("has_approval_dialog", &self.approval_dialog.is_some())
            .finish_non_exhaustive()
    }
}

/// Source of administrator-configured driver-host [`HostEndpoint`] allowlist for executing
/// `R0` commands declaring `network: "device"` (`CORE.BUS.POL.EGRESS` REQ-010, `D-059` §3).
pub trait HandshakeHostsSource: Send + Sync {
    /// Loads the current allowlist of configured driver-host endpoints (`0..=64`).
    /// Returning an empty vector grants no [`crate::policy::egress::HandshakePermit`].
    fn load(&self) -> Result<Vec<HostEndpoint>, BusError>;
}

/// Adapts [`BusEnv`] to [`UpgradeClock`] so [`EgressApproval::ask`] timestamps use the bus's
/// monotonic/wall clock.
pub(crate) struct EnvClock<'a>(pub(crate) &'a dyn BusEnv);

impl UpgradeClock for EnvClock<'_> {
    fn now(&mut self) -> EntryTime {
        self.0.now()
    }
}

/// Runs Stage 3 authorisation for every `SideEffect::X1` command (`CORE.BUS.POL.EGRESS`):
///
/// 1. Refuses any X1 command other than `egress.send@1` (`policy/no_approval`).
/// 2. Loads current destinations (failing closed to empty if unconfigured or unreadable).
/// 3. If `consent` is absent, an `approval_dialog` is attached at startup, and the caller is
///    a `human` outside MCP, gates on `SendParams::parse`, `destinations.lookup`, and
///    `policy::projection::authorise` BEFORE prompting [`EgressApproval::ask`].
/// 4. Reads `env.now()` strictly AFTER `EgressApproval::ask` returns so the monotonic age
///    check never observes a timestamp earlier than `approval.at()`.
/// 5. Delegates to [`crate::policy::egress::authorise`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn authorise_egress(
    call: &Call<'_>,
    inv: &Invocation,
    derived: &Principal,
    def: &CommandDef,
    validated: &Validated,
    mut consent: Option<EgressApproval>,
    egress: Option<&EgressConfig>,
    env: &dyn BusEnv,
) -> Result<(Principal, EgressDecision), BusError> {
    if def.id != SEND_COMMAND || def.major != 1 {
        return Err(BusError::Policy(
            PolicyReason::NoApproval,
            Detail::new(&format!("{}@{} is X1 but not the egress primitive", def.id, def.major)),
        ));
    }
    let destinations = egress.map(current_destinations).unwrap_or_default();
    if consent.is_none() && derived.kind() == PrincipalKind::Human && !is_mcp_channel(call.channel.kind()) {
        if let Some(dialog) = egress.and_then(|c| c.approval_dialog.as_ref()) {
            // Gate on params, configured destination, and projection/approval checks BEFORE
            // showing any human confirmation dialog.
            let parsed = SendParams::parse(validated.params().value())?;
            let dest = destinations.lookup(parsed.destination())?;
            let _ = authorise_projection_call(
                call.sessions,
                call.channel,
                def,
                validated.params(),
                inv.approval_of.as_ref(),
                call.view,
            )?;
            let mut clock = EnvClock(env);
            consent = Some(EgressApproval::ask(
                call.sessions,
                call.channel,
                dialog.as_ref(),
                &mut clock,
                parsed.artifact(),
                dest,
            )?);
        }
    }
    // Read `now` strictly AFTER any interactive dialog returns so monotonic age >= 0.
    let now = env.now();
    authorise_egress_policy(
        call.sessions,
        call.channel,
        def,
        validated.params(),
        inv.approval_of.as_ref(),
        consent,
        &destinations,
        call.view,
        &now,
    )
}

/// The destinations as they are now; none, with the reason, if they cannot be read.
fn current_destinations(cfg: &EgressConfig) -> Destinations {
    cfg.destinations.load().unwrap_or_else(|e| Destinations::refused(&e))
}

/// Runs Stage 6 for `egress.send@1`: re-reads current destinations at send time, issues a
/// Stage-6-scoped [`crate::policy::egress::NetPermit`] only for real (non-dry-run) sends,
/// and invokes [`EgressSender::send`] or [`EgressSender::dry_run`].
pub(crate) fn execute_egress_send(
    def: &CommandDef,
    cleared: Box<Cleared>,
    dry_run: bool,
    egress: Option<&EgressConfig>,
    ctx: &HandlerCtx,
) -> Result<Sent, BusError> {
    let Some(cfg) = egress else {
        return Err(BusError::Policy(
            PolicyReason::BadDestination,
            Detail::new("egress is not configured on this bus"),
        ));
    };
    let current = current_destinations(cfg);
    let sender = EgressSender::new(cfg.store.as_ref(), cfg.transports.as_borrowed());
    if dry_run {
        sender.dry_run(*cleared, &current, ctx)
    } else {
        let mut scope = PermitScope::new();
        let permit = issue_permit(def, &mut scope)?;
        sender.send(*cleared, &current, &permit, ctx)
    }
}

/// Runs synchronous Stage 6 handler execution with permits strictly scoped to this call:
/// - `dry_run == true`: zero permits, `ExecCaps::dry_run() == true`;
/// - `X1 | I1 | D1`: issues one [`crate::policy::egress::NetPermit`];
/// - `R0 && Network::Device` with non-empty configured hosts: issues one
///   [`crate::policy::egress::HandshakePermit`];
/// - all other classes: zero permits.
///
/// `append_unknown` gets what the handler reported by [`ExecCaps::set_append_unknown`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_stage_with_permits<'s>(
    handlers: &'s HandlerSet,
    id: &str,
    def: &CommandDef,
    view: &dyn StateView,
    params: &ValidParams,
    ctx: &HandlerCtx,
    dry_run: bool,
    handshake_hosts: Option<&dyn HandshakeHostsSource>,
    append_unknown: &Cell<bool>,
    table: &CommandTable,
) -> Result<Ran<'s>, BusError> {
    let runner = Runner::of(def, table, handlers, ctx);
    let runner = runner.as_ref().map(|r| r as &dyn SubRuns);
    if dry_run {
        let caps = ExecCaps::new(true, None, None).with_sub_runs(runner);
        return run_stage_extended(handlers, id, view, params, ctx, &caps);
    }
    if permits_network(def.side_effect) {
        let mut scope = PermitScope::new();
        let permit = issue_permit(def, &mut scope)?;
        let caps = ExecCaps::new(false, Some(&permit), None);
        return run_stage_extended(handlers, id, view, params, ctx, &caps);
    }
    if def.side_effect == SideEffect::R0 && def.network == Network::Device {
        if let Some(src) = handshake_hosts {
            let eps = src.load()?;
            if !eps.is_empty() {
                let mut scope = PermitScope::new();
                let hp = issue_handshake_permit(def, eps, &mut scope)?;
                let caps = ExecCaps::new(false, None, Some(&hp));
                return run_stage_extended(handlers, id, view, params, ctx, &caps);
            }
        }
    }
    let caps = ExecCaps::new(false, None, None).with_sub_runs(runner);
    let ran = run_stage_extended(handlers, id, view, params, ctx, &caps);
    append_unknown.set(caps.append_unknown());
    ran
}

/// Runs Stage 6 for an owned `Arc<dyn Handler>` inside a background job worker thread with
/// permits strictly scoped to Stage 6 and dropped before returning [`HandlerOutcome`].
pub(crate) fn run_cloned_handler_with_permits(
    handler: &dyn Handler,
    def: &CommandDef,
    view: &dyn StateView,
    params: &ValidParams,
    ctx: &HandlerCtx,
    handshake_hosts: Option<&dyn HandshakeHostsSource>,
    (table, handlers): (&CommandTable, &HandlerSet),
) -> Result<HandlerOutcome, BusError> {
    if ctx.cancel().is_cancelled() {
        return Err(BusError::Cancelled(CancelledReason::Requested, Detail::new("cancel requested before handler")));
    }
    if own_entry(&def.id, def.major).is_some() {
        return Err(BusError::Internal(
            InternalReason::InvariantViolated,
            Detail::new("a command that appends its own entry cannot run as a background job"),
        ));
    }
    let outcome = if permits_network(def.side_effect) {
        let mut scope = PermitScope::new();
        let permit = issue_permit(def, &mut scope)?;
        let caps = ExecCaps::new(false, Some(&permit), None);
        handler.run_extended(view, params, ctx, &caps).map_err(HandlerError::into_bus_error)?
    } else if def.side_effect == SideEffect::R0 && def.network == Network::Device {
        if let Some(src) = handshake_hosts {
            let eps = src.load()?;
            if !eps.is_empty() {
                let mut scope = PermitScope::new();
                let hp = issue_handshake_permit(def, eps, &mut scope)?;
                let caps = ExecCaps::new(false, None, Some(&hp));
                handler.run_extended(view, params, ctx, &caps).map_err(HandlerError::into_bus_error)?
            } else {
                let caps = ExecCaps::new(false, None, None);
                handler.run_extended(view, params, ctx, &caps).map_err(HandlerError::into_bus_error)?
            }
        } else {
            let caps = ExecCaps::new(false, None, None);
            handler.run_extended(view, params, ctx, &caps).map_err(HandlerError::into_bus_error)?
        }
    } else {
        let runner = Runner::of(def, table, handlers, ctx);
        let caps = ExecCaps::new(false, None, None).with_sub_runs(runner.as_ref().map(|r| r as &dyn SubRuns));
        handler.run_extended(view, params, ctx, &caps).map_err(HandlerError::into_bus_error)?
    };
    if ctx.cancel().is_cancelled() {
        for file in outcome.prepared {
            file.discard();
        }
        return Err(BusError::Cancelled(CancelledReason::Requested, Detail::new("cancel requested during handler")));
    }
    Ok(outcome)
}
