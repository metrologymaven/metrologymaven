//! The in-process bus port: sessions, human upgrade and calls. Spec node `CORE.BUS.PORT`.
//!
//! [`LocalPort`] implements [`fid_bus_api::BusPort`] over a composed [`Bus`]. One port is one
//! authenticated connection: it owns its [`SessionKey`] and, after a confirmed upgrade, its
//! [`UpgradeGrant`], and neither ever leaves this crate. No operation of a port returns,
//! clones or accepts the key, the grant or a pending upgrade (REQ-004); a surface holding a
//! port can only ask for one call at a time, read the principal kind the bus derives, and ask
//! for a human upgrade.
//!
//! Who confirms an upgrade, the OS user a port's channel carries and the clock of the upgrade
//! come from the [`SessionHost`], whose constructor takes only `fid-bus` types (REQ-003). Only
//! code that links `fid-bus` (the composition root, `AUTO.SURF.COMPOSE`) can build one, so a
//! script cannot pick its own presence provider and make itself `human` (REQ-CORE.BUS.PRIN-003,
//! -009, -010, -011).
//!
//! **Port kinds.** A port is opened as `cli`, `python`, `control`, `mcp` or `gui` only
//! ([`PortKind`], REQ-001). There is no way to open an `internal`, `device`, `service`
//! or server channel through a port. `gui` is the window of the app: its calls are recorded as those of a
//! person without an upgrade (REQ-CORE.BUS.PRIN-005), because the program says so, and with the rights of a script
//! (REQ-018, [`Principal::rights`]). An agent that clicks in the window is recorded as that person.
//!
//! **Locks.** The [`SessionTable`] sits behind a mutex in the host that is held only to read or change
//! it. A call takes the table as it is and holds no lock while it runs, so other ports of the same host
//! keep calling, opening and ending, also to stop that call (REQ-017). If the table changes meanwhile, a
//! new one takes its place; a session that ends and a grant that is revoked end in the old one too.
//! [`PendingUpgrade::confirm`](crate::principal::PendingUpgrade::confirm), which asks a person, runs
//! with no lock held (AC-5). The entry of an upgrade waits for its turn on its branch as a command does.
//! The host clock is locked only for each reading, never across the prompt.
//!
//! **Upgrade order** (REQ-007 .. REQ-011, REQ-015). [`BusPort::confirm_human`] runs
//! `prepare_upgrade` first (a `control` or `mcp` port gets `upgrade_refused/channel` whatever
//! the host's provider), then refuses `upgrade_refused/declined` with detail
//! [`NO_PRESENCE_PROVIDER`] when the host has no provider (nobody is asked), then asks the
//! person, then commits the `principal_upgrade` entry on the bus's [`UpgradeJournal`]. A bus
//! with no upgrade journal (the no-project bus) cannot record it, so the port holds the
//! confirmation as pending and stays `script`; [`LocalPort::attach`] to a bus with an upgrade
//! journal commits it before switching. A port whose grant is recorded on one journal moves
//! only to a bus with the same [`JournalId`]: a grant is never carried to a journal that has
//! no `principal_upgrade` entry for it (REQ-CORE.BUS.PRIN-011).
//!
//! **Errors** (REQ-012). Every failure is an [`ApiError`] with the bus error's code, reason and
//! detail unchanged and the stage that raised it: the pipeline stage for a call, `session` for
//! the upgrade steps, the call's inputs, deriving the principal, opening and attaching. The
//! stage report does not tell a hidden command from an unknown one: both are refused byte for
//! byte alike at the `resolve` stage (D-035).
//!
//! The port reads no principal kind, upgrade state or identity from environment variables,
//! argv, files or call parameters (REQ-014): the identity is the host's OS user, and the call
//! parameters go to the bus as the command's parameters only. Determinism N (presence prompts,
//! clock reads, locks); a call keeps the determinism of its command.

#![deny(clippy::wildcard_enum_match_arm, clippy::match_wildcard_for_single_variants)]

use crate::error::{BusError, Code, Detail, InternalReason, PreconditionReason, UpgradeRefusedReason};
use crate::handler::{CancelSource, CancelToken, Event, StateView};
use crate::pipeline::{Bus, Call, CommandResult, Invocation, Stage};
use crate::principal::{
    Channel, ChannelKind, ClientId, ConfirmedUpgrade, HumanPresence, Identity, JournalAppend, OsUser, Principal,
    PrincipalId, PrincipalRef, SessionId, SessionKey, SessionTable, UpgradeClock, UpgradeContext, UpgradeGrant,
};
use fid_bus_api::{ApiError, ApiReply, ApiStage, BusCall, BusPort, CancelFlag, ChannelInfo, InvalidApiError, PortKind};
use fid_canon::CValue;
use fid_journal::EntryTime;
use fid_registry::PredContext;
use fid_types::PrincipalKind;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// The detail of the `upgrade_refused/declined` refusal of a host with no presence provider
/// (REQ-008).
pub const NO_PRESENCE_PROVIDER: &str = "no_presence_provider";
/// The detail of the `precondition/false` refusal of [`LocalPort::attach`] (REQ-015).
pub const OTHER_JOURNAL: &str = "upgrade recorded on another journal";

fn invariant(detail: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(detail))
}

/// The channel kind of a port kind. Total, no wildcard; never `gui` (REQ-001).
pub const fn channel_kind(kind: PortKind) -> ChannelKind {
    match kind {
        PortKind::Cli => ChannelKind::Cli,
        PortKind::Python => ChannelKind::Python,
        PortKind::Control => ChannelKind::Control,
        PortKind::Mcp => ChannelKind::Mcp,
        PortKind::Gui => ChannelKind::Gui,
    }
}

/// The API stage of a pipeline stage; `None` (an error raised outside the stages) is
/// `session` (REQ-012).
fn api_stage(stage: Option<Stage>) -> ApiStage {
    match stage {
        None => ApiStage::Session,
        Some(Stage::Resolve) => ApiStage::Resolve,
        Some(Stage::Validate) => ApiStage::Validate,
        Some(Stage::Authorise) => ApiStage::Authorise,
        Some(Stage::Precondition) => ApiStage::Precondition,
        Some(Stage::Route) => ApiStage::Route,
        Some(Stage::Handler) => ApiStage::Handler,
        Some(Stage::Effects) => ApiStage::Effects,
        Some(Stage::Commit) => ApiStage::Commit,
    }
}

/// A bus error as an [`ApiError`] raised at `stage`, with its code, reason and detail
/// unchanged (REQ-012). Every code and reason of the catalogue and every [`Detail`] fit, so
/// this never fails for an error of this build ([`SessionHost::new`] checks the catalogue).
pub fn to_api_error(e: &BusError, stage: ApiStage) -> Result<ApiError, InvalidApiError> {
    ApiError::new(e.code().as_str(), e.reason(), e.detail().as_untrusted_str(), stage)
}

// ------------------------------------------------------------------ journals and call parts

/// Names one Record Journal for the upgrade rule of [`LocalPort::attach`] (REQ-015). Opaque:
/// issued only by [`JournalId::fresh`], from a process-wide counter that never repeats, so
/// two journals never share an ID by accident or by choice of a name. The composition root
/// issues one per open project's record stream and gives it to every [`LocalBus`] over that
/// stream.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JournalId(u64);

static NEXT_JOURNAL: AtomicU64 = AtomicU64::new(1);

impl JournalId {
    /// A new ID, never issued before in this process. Fails only once the process has used
    /// up every number.
    pub fn fresh() -> Result<JournalId, BusError> {
        let mut current = NEXT_JOURNAL.load(Ordering::Relaxed);
        loop {
            let Some(next) = current.checked_add(1) else {
                return Err(invariant("journal ID numbers exhausted"));
            };
            match NEXT_JOURNAL.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return Ok(JournalId(current)),
                Err(actual) => current = actual,
            }
        }
    }
}

impl fmt::Display for JournalId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "journal#{}", self.0)
    }
}

/// Where a bus's `principal_upgrade` entries go: the Record Journal named by `id`, its append
/// and the stream, branch and manifests of the entry.
pub struct UpgradeJournal {
    id: JournalId,
    append: Mutex<Box<dyn JournalAppend + Send>>,
    ctx: UpgradeContext,
}

impl UpgradeJournal {
    /// The upgrade journal of the Record Journal `id`, appending through `append`.
    pub fn new(id: JournalId, append: Box<dyn JournalAppend + Send>, ctx: UpgradeContext) -> UpgradeJournal {
        UpgradeJournal { id, append: Mutex::new(append), ctx }
    }

    /// The Record Journal this appends to.
    pub fn id(&self) -> &JournalId {
        &self.id
    }
}

impl fmt::Debug for UpgradeJournal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UpgradeJournal").field("id", &self.id).field("ctx", &self.ctx).finish_non_exhaustive()
    }
}

/// The per-call inputs of a [`LocalBus`]: the state a call runs against and its precondition
/// roots besides `params`. Implemented by the composition root; called once per call, before
/// the session table is locked.
pub trait CallParts: Send + Sync {
    /// The state view (at the head of the branch the call commits to) and the precondition
    /// roots of one call on `channel`.
    #[allow(clippy::type_complexity)]
    fn inputs(&self, channel: &dyn Channel) -> Result<(Box<dyn StateView>, Box<dyn PredContext>), BusError>;

    /// The precondition roots of a call that has some of its own, which depend on who calls and
    /// for what: who owns the job to cancel, for example. `None`: those of [`CallParts::inputs`].
    /// A refusal is that of the precondition, with a better reason than that it is false.
    fn roots_of(&self, _principal: &Principal, _call: &BusCall) -> Result<Option<Box<dyn PredContext>>, BusError> {
        Ok(None)
    }

    /// The inputs of a call of `command`, if they are other than [`CallParts::inputs`]: a promotion
    /// commits to the branch that it adopts work into, not to that of the agent who calls it.
    #[allow(clippy::type_complexity)]
    fn inputs_of(
        &self,
        _command: &fid_types::CommandId,
        channel: &dyn Channel,
    ) -> Result<(Box<dyn StateView>, Box<dyn PredContext>), BusError> {
        self.inputs(channel)
    }

    /// The session of `channel` is over: what was kept for it alone may go.
    fn end_session(&self, _channel: &dyn Channel) {}
}

/// One composed [`Bus`] as ports use it: the bus, its per-call parts and, for a bus over a
/// project, its upgrade journal.
pub struct LocalBus {
    bus: Bus,
    parts: Arc<dyn CallParts>,
    upgrades: Option<UpgradeJournal>,
}

impl LocalBus {
    /// A bus for ports. `upgrades` is `None` for a bus with no Record Journal to record a
    /// `principal_upgrade` on (the no-project bus).
    pub fn new(bus: Bus, parts: Arc<dyn CallParts>, upgrades: Option<UpgradeJournal>) -> LocalBus {
        LocalBus { bus, parts, upgrades }
    }

    /// The Record Journal this bus records upgrades on, if any.
    pub fn upgrade_journal(&self) -> Option<&JournalId> {
        self.upgrades.as_ref().map(UpgradeJournal::id)
    }
}

impl fmt::Debug for LocalBus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalBus").field("bus", &self.bus).field("upgrades", &self.upgrades).finish_non_exhaustive()
    }
}

// ------------------------------------------------------------------ the session host

/// The table to change: a copy if a running call still uses this one.
fn own(table: &mut Arc<SessionTable>) -> Result<&mut SessionTable, BusError> {
    if Arc::get_mut(table).is_none() {
        *table = Arc::new(table.snapshot());
    }
    Arc::get_mut(table).ok_or_else(|| invariant("a new session table is shared"))
}

/// The host clock, locked for one reading at a time, so no lock is held while a person is
/// asked.
struct HostClock<'a>(&'a Mutex<Box<dyn UpgradeClock + Send>>);

impl UpgradeClock for HostClock<'_> {
    fn now(&mut self) -> EntryTime {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).now()
    }
}

/// The sessions of one process: the [`SessionTable`], the OS user every port's channel
/// carries, the presence provider (or none) and the upgrade clock.
pub struct SessionHost {
    sessions: Mutex<Arc<SessionTable>>,
    os_user: OsUser,
    presence: Option<Arc<dyn HumanPresence + Send + Sync>>,
    clock: Mutex<Box<dyn UpgradeClock + Send>>,
    /// Returned for a bus error that does not fit an [`ApiError`], which [`SessionHost::new`]
    /// rules out for this build's catalogue.
    fallback: ApiError,
}

impl SessionHost {
    /// Whether there is a provider that can confirm that a person is present. Without one no port becomes
    /// that of a person.
    pub fn asks_a_person(&self) -> bool {
        self.presence.is_some()
    }

    /// A host whose ports carry `os_user` as their authenticated identity, whose upgrades ask
    /// `presence` (none: every upgrade is refused) and read `clock`.
    ///
    /// Checks first that every code and reason of the bus error catalogue builds an
    /// [`ApiError`]; otherwise `internal/invariant_violated` and no host.
    pub fn new(
        os_user: OsUser,
        presence: Option<Arc<dyn HumanPresence + Send + Sync>>,
        clock: Box<dyn UpgradeClock + Send>,
    ) -> Result<SessionHost, BusError> {
        for code in Code::ALL {
            for reason in code.reasons() {
                if ApiError::new(code.as_str(), reason, "", ApiStage::Session).is_err() {
                    return Err(invariant(&format!("bus error {code}/{reason} does not fit the API error")));
                }
            }
        }
        let fallback = ApiError::new(
            "internal",
            "invariant_violated",
            "a bus error does not fit the API error",
            ApiStage::Session,
        )
        .map_err(|e| invariant(&e.to_string()))?;
        Ok(SessionHost {
            sessions: Mutex::new(Arc::new(SessionTable::new())),
            os_user,
            presence,
            clock: Mutex::new(clock),
            fallback,
        })
    }

    /// Opens a port of `kind` on `bus`: a new session from [`SessionTable::open_session`]
    /// labelled `label`, whose channel presents this host's OS user (REQ-002). The port starts
    /// as `script` (`cli`, `python`), `agent` (`control`, `mcp`) or, for the window of the app (`gui`), as a person
    /// with the rights of a script: that it is a person is the word of the program (D-072).
    pub fn open(self: &Arc<Self>, kind: PortKind, label: SessionId, bus: Arc<LocalBus>) -> Result<LocalPort, ApiError> {
        let key = self.change(|table| table.open_session(label)).map_err(|e| self.api_error(&e, ApiStage::Session))?;
        let channel = LocalChannel {
            kind,
            os_user: self.os_user.clone(),
            client: None,
            as_account: false,
            key,
            grant: None,
            review_branch: None,
            cancel: CancelToken::never(),
            canceller: CallCanceller::default(),
        };
        Ok(LocalPort { host: Arc::clone(self), bus, channel: Some(channel), pending: None, recorded_on: None })
    }

    /// Opens an `mcp` port, as [`SessionHost::open`] does, whose session is the agent configured
    /// as `client` (CORE.BUS.ROUTE REQ-001: its commits go to `agent/<client>/<n>`). The trusted
    /// host names the agent, from its own configuration and never from what a client says of
    /// itself. A name that reduces to nothing is `validation/bad_branch_name` and opens no port.
    pub fn open_agent(
        self: &Arc<Self>,
        label: SessionId,
        client: ClientId,
        bus: Arc<LocalBus>,
    ) -> Result<LocalPort, ApiError> {
        crate::route::reduce_client_name(client.as_str()).map_err(|e| self.api_error(&e, ApiStage::Session))?;
        let mut port = self.open(PortKind::Mcp, label, bus)?;
        if let Some(channel) = &mut port.channel {
            channel.client = Some(client);
        }
        Ok(port)
    }

    /// [`SessionHost::open_agent`] for an entry that a version before D-072 wrote: its principal is
    /// the account and not the agent. Only a replay needs it.
    pub fn open_agent_as_account(
        self: &Arc<Self>,
        label: SessionId,
        client: ClientId,
        bus: Arc<LocalBus>,
    ) -> Result<LocalPort, ApiError> {
        let mut port = self.open_agent(label, client, bus)?;
        if let Some(channel) = &mut port.channel {
            channel.as_account = true;
        }
        Ok(port)
    }

    /// The number of sessions of this host that hold a live upgrade grant.
    pub fn upgraded_sessions(&self) -> usize {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    /// The table as it is now. A call keeps it while it runs and holds no lock, so that ports open, end
    /// and call meanwhile (REQ-017).
    fn read(&self) -> Result<Arc<SessionTable>, BusError> {
        let table = self.sessions.lock().map_err(|_| invariant("the session table lock is poisoned"))?;
        Ok(Arc::clone(&table))
    }

    /// Changes the table. Calls that run keep the one that they began with.
    fn change<T>(&self, f: impl FnOnce(&mut SessionTable) -> Result<T, BusError>) -> Result<T, BusError> {
        let mut table = self.sessions.lock().map_err(|_| invariant("the session table lock is poisoned"))?;
        f(own(&mut table)?)
    }

    fn api_error(&self, e: &BusError, stage: ApiStage) -> ApiError {
        to_api_error(e, stage).unwrap_or_else(|_| self.fallback.clone())
    }
}

impl fmt::Debug for SessionHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionHost")
            .field("os_user", &self.os_user)
            .field("presence", &self.presence.is_some())
            .finish_non_exhaustive()
    }
}

// ------------------------------------------------------------------ the port

/// Asks to stop the call that a port runs, from another thread. The handler of the call decides
/// where it can stop; a call that has begun to commit is not stopped. It holds nothing of the
/// port and does nothing while no call runs.
#[derive(Debug, Clone, Default)]
pub struct CallCanceller(Arc<Mutex<Option<CancelSource>>>);

impl CallCanceller {
    /// Prepares for the next call: from now on [`CallCanceller::cancel`] stops it, also before the bus has
    /// begun with it.
    pub fn arm(&self) {
        *self.slot() = Some(CancelSource::new());
    }
    /// Forgets a prepared call that did not come.
    pub fn disarm(&self) {
        *self.slot() = None;
    }
    /// Asks the running call to stop. Returns whether there was one that was not asked before.
    pub fn cancel(&self) -> bool {
        self.slot().as_ref().is_some_and(CancelSource::request_cancel)
    }
    fn slot(&self) -> std::sync::MutexGuard<'_, Option<CancelSource>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A port's authenticated channel: its kind, the host's OS user, the bus-issued key and the
/// grant, if any. Private to this crate (REQ-004).
struct LocalChannel {
    kind: PortKind,
    os_user: OsUser,
    /// The agent name the host configured, only on a port of [`SessionHost::open_agent`].
    client: Option<ClientId>,
    /// The principal is the account, see [`SessionHost::open_agent_as_account`].
    as_account: bool,
    key: SessionKey,
    review_branch: Option<fid_journal::branch::BranchName>,
    grant: Option<UpgradeGrant>,
    /// Of the call that runs, and of no other.
    cancel: CancelToken,
    canceller: CallCanceller,
}

impl Channel for LocalChannel {
    fn cancel(&self) -> CancelToken {
        self.cancel.clone()
    }

    fn kind(&self) -> ChannelKind {
        channel_kind(self.kind)
    }

    fn authenticated_identity(&self) -> Option<Identity> {
        let account = PrincipalId::from(&self.os_user);
        let mut identity = Identity::new(account.clone());
        // The entry of an agent names the agent, and on whose behalf it works (D-072). The name is
        // that of its branch.
        let client = self.client.as_ref().filter(|_| !self.as_account);
        let name = client.and_then(|c| crate::route::reduce_client_name(c.as_str()).ok());
        if let Some(name) = name.and_then(|n| PrincipalId::new(&n).ok()) {
            identity.subject = name;
            identity.acting_for = Some(PrincipalRef { kind: PrincipalKind::Human, id: account });
        }
        identity.os_user = Some(self.os_user.clone());
        identity.client_id = self.client.clone();
        Some(identity)
    }

    fn review_branch(&self) -> Option<&fid_journal::branch::BranchName> {
        self.review_branch.as_ref()
    }

    fn claims_person(&self) -> bool {
        self.kind == PortKind::Gui
    }

    fn session(&self) -> &SessionKey {
        &self.key
    }

    fn upgrade_grant(&self) -> Option<&UpgradeGrant> {
        self.grant.as_ref()
    }
}

/// One authenticated connection to a [`LocalBus`] (module docs). Not `Clone`. Closing or
/// dropping it ends its session, which revokes its grant (REQ-013).
pub struct LocalPort {
    host: Arc<SessionHost>,
    bus: Arc<LocalBus>,
    /// `None` only while the port is being dropped.
    channel: Option<LocalChannel>,
    /// A confirmed upgrade the port's bus could not record (no upgrade journal, REQ-009).
    pending: Option<ConfirmedUpgrade>,
    /// The journal the port's grant is recorded on; `Some` exactly while it holds a grant.
    recorded_on: Option<JournalId>,
}

impl fmt::Debug for LocalPort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalPort")
            .field("kind", &self.channel.as_ref().map(|c| c.kind))
            .field("session", &self.channel.as_ref().map(|c| c.key.journal_id()))
            .field("pending", &self.pending.is_some())
            .field("recorded_on", &self.recorded_on)
            .finish_non_exhaustive()
    }
}

/// The reply of a call's result. A dry run is always [`ApiReply::DryRun`], never a committed
/// or computed reply, so what a call would do never looks like what it did (D-045).
fn reply(result: CommandResult, host: &SessionHost) -> ApiReply {
    match result {
        CommandResult::Done { result, entry: Some(hash), .. } => {
            ApiReply::Committed { entry: fid_types::Digest::from_bytes(hash.0), result }
        }
        CommandResult::Done { result, entry: None, .. } => ApiReply::Computed { result },
        CommandResult::Job { job_id } => ApiReply::Failed(host.api_error(
            &invariant(&format!("synchronous port received unexpected CommandResult::Job({job_id})")),
            ApiStage::Route,
        )),
        CommandResult::Pending { request_id, .. } => ApiReply::RequestFiled { request_id: request_id.to_string() },
        CommandResult::DryRun { events, answer } => {
            let events = CValue::Arr(events.iter().map(Event::to_value).collect());
            let mut shown = BTreeMap::from([("events".to_string(), events)]);
            shown.extend(answer.map(|answer| ("answer".to_string(), answer)));
            ApiReply::DryRun { result: CValue::Obj(shown) }
        }
        CommandResult::WouldFile { command } => ApiReply::DryRun {
            result: CValue::Obj(BTreeMap::from([("would_file".to_string(), CValue::Str(command.to_string()))])),
        },
    }
}

impl LocalPort {
    /// What cancels the calls of this port.
    pub fn canceller(&self) -> CallCanceller {
        self.channel.as_ref().map(|c| c.canceller.clone()).unwrap_or_default()
    }

    fn chan(&self) -> Result<&LocalChannel, BusError> {
        self.channel.as_ref().ok_or_else(|| invariant("the port is closed"))
    }

    fn kind(&self) -> PortKind {
        self.channel.as_ref().map_or(PortKind::Cli, |c| c.kind)
    }

    /// Moves the port to `bus` (REQ-010, REQ-011, REQ-015). A pending upgrade is committed
    /// on `bus`'s upgrade journal first, and the port switches only once that succeeded; if
    /// the commit fails, the pending upgrade is dropped, the port stays `script` on its
    /// current bus and the commit error is returned. A port holding a grant moves only to a
    /// bus whose upgrade journal has the same [`JournalId`], else `precondition/false` with
    /// detail [`OTHER_JOURNAL`], staying where it is. Errors report stage `session`.
    pub fn attach(&mut self, bus: Arc<LocalBus>) -> Result<(), ApiError> {
        self.attach_to(bus).map_err(|e| self.host.api_error(&e, ApiStage::Session))
    }

    fn attach_to(&mut self, bus: Arc<LocalBus>) -> Result<(), BusError> {
        if let Some(confirmed) = self.pending.take() {
            match &bus.upgrades {
                // The person answered before this journal was open: the entry keeps that time, and the
                // journal refuses it if somebody has written since.
                Some(journal) => self.commit(confirmed, &bus, journal, false)?,
                None => self.pending = Some(confirmed),
            }
        } else if let Some(recorded) = &self.recorded_on {
            if bus.upgrade_journal() != Some(recorded) {
                return Err(BusError::Precondition(PreconditionReason::False, Detail::new(OTHER_JOURNAL)));
            }
        }
        if let Some(channel) = &mut self.channel {
            channel.review_branch = None;
        }
        self.bus = bus;
        Ok(())
    }

    /// The principal the bus derives for the port's channel now, as every call on it has. For a host
    /// that issues a series of calls for one caller and has to name who that is.
    pub fn principal(&self) -> Result<Principal, ApiError> {
        let derived = self.chan().and_then(|channel| self.host.read()?.derive_principal(channel));
        derived.map_err(|e| self.host.api_error(&e, ApiStage::Session))
    }

    /// The channel that every call on the port comes over: a host asks with it where the caller works.
    pub fn caller(&self) -> Result<&dyn Channel, ApiError> {
        self.chan().map(|c| c as &dyn Channel).map_err(|e| self.host.api_error(&e, ApiStage::Session))
    }

    /// Whether the port holds a confirmed upgrade that no journal has recorded yet (read by
    /// the composition root's raw-path rule).
    pub fn has_pending_upgrade(&self) -> bool {
        self.pending.is_some()
    }

    /// Select a read-only proposal context on this connection, cleared
    /// automatically upon attaching another project bus. This neither
    /// assigns a write branch nor changes the authenticated principal.
    pub fn set_review_branch(&mut self, branch: Option<fid_journal::branch::BranchName>) {
        if let Some(channel) = &mut self.channel {
            channel.review_branch = branch;
        }
    }

    /// Gives the session the name of an authenticated agent client, which no local port has yet
    /// and without which an agent writes nothing. For tests of what agents write.
    #[cfg(any(test, feature = "test-support"))]
    pub fn authenticate_client_for_tests(&mut self, client: crate::principal::ClientId) {
        if let Some(channel) = self.channel.as_mut() {
            channel.client = Some(client);
        }
    }

    /// Closes the port: ends its session, revoking its grant (REQ-013).
    pub fn close(self) {}

    /// The three upgrade steps (module docs).
    fn upgrade(&mut self) -> Result<(), BusError> {
        let pending = {
            let table = self.host.read()?;
            table.prepare_upgrade(self.chan()?)?
        };
        let Some(presence) = self.host.presence.clone() else {
            return Err(BusError::UpgradeRefused(UpgradeRefusedReason::Declined, Detail::new(NO_PRESENCE_PROVIDER)));
        };
        let confirmed = pending.confirm(presence.as_ref(), &mut HostClock(&self.host.clock))?;
        let bus = Arc::clone(&self.bus);
        match &bus.upgrades {
            Some(journal) => self.commit(confirmed, &bus, journal, true),
            None => {
                self.pending = Some(confirmed);
                Ok(())
            }
        }
    }

    /// Records `confirmed` on `journal`, that of `bus`, and keeps the grant. The entry moves the head of
    /// its branch, so it waits for its turn there like the entry of a command. `now`: it gets the time of
    /// that turn, because the person answered with this journal open and only commands of this program
    /// came in between. On error nothing changes and the port stays as it was.
    fn commit(
        &mut self,
        confirmed: ConfirmedUpgrade,
        bus: &LocalBus,
        journal: &UpgradeJournal,
        now: bool,
    ) -> Result<(), BusError> {
        let branch = fid_journal::branch::BranchName::parse(&journal.ctx.branch)
            .map_err(|e| invariant(&format!("the branch of the upgrade journal: {e:?}")))?;
        let confirmed = |time| if now { confirmed.written_at(time) } else { confirmed };
        let grant = bus.bus.alone_on(&branch, |time| {
            self.host.change(|table| {
                let mut append =
                    journal.append.lock().map_err(|_| invariant("the upgrade journal lock is poisoned"))?;
                table.commit_upgrade(confirmed(time), &mut **append, &journal.ctx)
            })
        })?;
        let channel = self.channel.as_mut().ok_or_else(|| invariant("the port is closed"))?;
        channel.grant = Some(grant);
        self.recorded_on = Some(journal.id.clone());
        Ok(())
    }

    /// A call that the host makes itself for a program run it carries out ([`Invocation::for_run`]): it may create
    /// the branch `run/<run_id>` and write the outcome, which no call that comes in over the port can (D-072).
    /// For the code that runs programs, never for a transport and never for a step of the program. Nobody stops it:
    /// a run that is cancelled still has to write how it ended.
    pub fn call_for_run(&mut self, call: &BusCall) -> ApiReply {
        self.reply_of(self.run(call, true))
    }

    fn reply_of(&self, ran: Result<ApiReply, (ApiStage, BusError)>) -> ApiReply {
        match ran {
            Ok(reply) => reply,
            Err((stage, e)) => ApiReply::Failed(self.host.api_error(&e, stage)),
        }
    }

    /// One call (REQ-006): the bus's inputs, then one [`Bus::execute`] with the sessions as they are now.
    fn run(&self, call: &BusCall, for_run: bool) -> Result<ApiReply, (ApiStage, BusError)> {
        let session = |e: BusError| (ApiStage::Session, e);
        let channel = self.chan().map_err(session)?;
        let (view, roots) = self.bus.parts.inputs_of(&call.command, channel).map_err(session)?;
        let mut inv = Invocation::new(call.command.clone(), call.params.clone());
        inv.dry_run = call.dry_run || self.bus.bus.asks_for_dry_run(&inv);
        inv.for_run = for_run;
        let table = self.host.read().map_err(session)?;
        // Without a principal the bus refuses the call itself.
        let own = match table.derive_principal(channel) {
            Ok(principal) => self.bus.parts.roots_of(&principal, call).map_err(|e| (ApiStage::Precondition, e))?,
            Err(_) => None,
        };
        let roots = own.unwrap_or(roots);
        let call = Call { sessions: &table, channel, view: &*view, roots: &*roots };
        let result = self.bus.bus.execute_staged(&call, &inv);
        Ok(reply(result.map_err(|(stage, e)| (api_stage(stage), e))?, &self.host))
    }
}

impl BusPort for LocalPort {
    fn channel(&self) -> ChannelInfo {
        ChannelInfo {
            kind: self.kind(),
            identity: self.host.os_user.as_str().to_string(),
            session: self.channel.as_ref().map(|c| c.key.journal_id()).unwrap_or_default(),
        }
    }

    /// What [`SessionTable::derive_principal`] derives for the port's channel now (REQ-005).
    /// If it cannot derive (a poisoned lock), the kind before any upgrade.
    fn principal_kind(&self) -> PrincipalKind {
        let base = channel_kind(self.kind()).base_kind();
        let Some(channel) = &self.channel else { return base };
        match self.host.read() {
            Ok(table) => table.derive_principal(channel).map_or(base, |p| p.kind()),
            Err(_) => base,
        }
    }

    fn confirm_human(&mut self) -> Result<(), ApiError> {
        self.upgrade().map_err(|e| self.host.api_error(&e, ApiStage::Session))
    }

    fn call_cancellable(&mut self, call: &BusCall, cancel: Arc<dyn CancelFlag>) -> ApiReply {
        let set = |port: &mut LocalPort, token| {
            if let Some(channel) = &mut port.channel {
                channel.cancel = token;
            }
        };
        // Either the caller stops the call, or whoever holds the canceller of the port.
        let canceller = self.canceller();
        // One that was asked to stop before it came here stays so (`CallCanceller::arm`).
        let asked = canceller.slot().get_or_insert_with(CancelSource::new).token();
        let either = CancelToken::either(asked, CancelToken::of(cancel));
        set(self, either);
        let ran = self.run(call, false);
        set(self, CancelToken::never());
        *canceller.slot() = None;
        self.reply_of(ran)
    }
}

impl Drop for LocalPort {
    fn drop(&mut self) {
        self.pending = None;
        if let Some(channel) = self.channel.take() {
            self.bus.parts.end_session(&channel);
            let LocalChannel { key, .. } = channel;
            let mut table = self.host.sessions.lock().unwrap_or_else(PoisonError::into_inner);
            if let Ok(table) = own(&mut table) {
                table.end_session(key);
            }
        }
    }
}
