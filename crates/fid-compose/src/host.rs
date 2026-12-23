//! The in-process host: the process's OS user and session host, the presence providers, the
//! one port of the process, opening a project and handing out the transport
//! (REQ-AUTO.SURF.COMPOSE-007 .. -014, -016).
//!
//! **Identity.** The OS user of every session is the process's OS account, read from the OS
//! ([`process_os_user`]): the SID of the Windows process token user, or `uid:<n>` for the POSIX
//! real user ID. Nothing is read from environment variables, argv, files or parameters. A
//! lookup failure is `unauthenticated/no_identity` and no host is built.
//!
//! **Presence.** [`PRESENCE_PROVIDERS`] lists the shipped `HumanPresence` implementations by
//! platform. It is empty, so [`SessionHost::new`] gets no provider and every
//! [`InProcessHost::confirm_human`] fails with `upgrade_refused/declined`, detail
//! `no_presence_provider`, and the port stays `script` (fail closed; PRIN-003, -009 .. -011).
//!
//! **Opening a project** ([`InProcessHost::open_project`]):
//!
//! - a `root:` handle resolves through the approved roots of `CORE.BUS.POL.FS`
//!   (`resolve_folder`, as `project.open_project@1` declares its `source`), with the
//!   principal of a fresh `cli` session, which is never `human`; nothing opens if it does not
//!   resolve. A project in an import root opens read-only only;
//! - a raw path is refused with `policy/raw_path_refused`, before anything is opened or
//!   locked, unless the port is `human` or holds a person-confirmed upgrade still pending. For a
//!   pending upgrade the project is opened and its bus composed, and the port is attached, which
//!   records the upgrade on that project's Record Journal first (REQ-CORE.BUS.PORT-010). Only if
//!   the port is then `human`, that is its grant is journalled, is the project kept. Otherwise
//!   (a read-only project, which has no upgrade journal, or a failed append) the port goes
//!   back to the no-project bus, the project and its lock are released, and the open fails with
//!   `raw_path_refused`. So a port never calls a project opened by raw path unless a
//!   `principal_upgrade` entry for its session is on that project's journal;
//! - a port that holds a grant moves only to a bus with the same Record Journal
//!   (REQ-CORE.BUS.PORT-015), so a human upgrade is never carried to another project: the
//!   attach is refused and the project released. One host opens at most one project.
//!
//! **Transport.** [`InProcessHost::into_transport`] hands out a [`HostTransport`]: the
//! `AUTO.SURF.INPROC` transport over the port, then the project guard. Dropping it closes the
//! port first and then releases the project and its lock (REQ-013).

use crate::compose::damaged::{tell, Rest};
use crate::compose::{Composition, OpenProject, OpenedProject, ProjectGuard, SystemUpgradeClock};
use crate::control::CallControl;
use crate::lifecycle::Warnings;
use crate::managed::{Administrator, Stop};
use crate::run_jobs::{AgentPort, Shared, PATIENCE};
use crate::runs::{Quiet, RunDesk};
use crate::settings::SettingsFiles;
use fid_bus::error::{
    BusError, Detail, InternalReason, PolicyReason, PreconditionReason, UnauthenticatedReason, ValidationReason,
};
use fid_bus::policy::fs::{resolve_folder, Root, RootKind, Roots, MAX_RAW_PATH_BYTES};
use fid_bus::port::{channel_kind, to_api_error, LocalBus, LocalPort, SessionHost};
use fid_bus::principal::{
    Channel, ChannelKind, ClientId, HumanPresence, Identity, OsUser, Principal, PrincipalId, SessionId, SessionKey,
    SessionTable, UpgradeGrant,
};
use fid_bus::route::{next_agent_branch_number, reduce_client_name};
use fid_bus_api::{ApiError, ApiReply, ApiStage, BusCall, BusPort, CancelFlag, ChannelInfo, PortKind, PrincipalKind};
use fid_capture::rec::policy::RecordingPolicy;
use fid_cli::dispatch::Advice;
use fid_cli::units::Units;
use fid_journal::JournalError;
use fid_store::cas::SHA256_DIR;
use fid_store::layout::DB_COMPANIONS;
use fid_store::layout::{BLOBS_DIR, CREATED_ENTRIES, DB_FILE};
use fid_store::settings::{user_config_dir, FileStore, Scope, Sources};
use fid_store::{LockInfo, OpenMode, ProjectLocation, Store, StoreError, TxnError, VerifiedFolder};
use fid_surface::inproc::InProcTransport;
use fid_surface::jobs::{BusEvent, BusRequest, BusTransport, SendError, SystemKeySource};
use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

// ------------------------------------------------------------------ errors

/// Why the host could not be built or a project not opened.
#[derive(Debug, Clone, PartialEq)]
pub enum HostError {
    /// A bus error, unchanged: `policy/raw_path_refused`, `policy/bad_handle` and the other
    /// file-policy refusals, `unauthenticated/no_identity`, attach and upgrade errors.
    Bus(ApiError),
    /// The store or the journal refused to open the project: its code (for example `locked`,
    /// with the holder when the lock record could be read) and detail.
    /// `advice` is what a person can do about a lock if it cannot be seen from here whether its holder still
    /// has the project open.
    Store { code: String, detail: String, holder: Option<LockInfo>, advice: Option<String> },
    /// A bus error that does not fit an [`ApiError`] (never for this build's catalogue).
    Internal(String),
}

impl HostError {
    /// The bus error code, or the storage code.
    pub fn code(&self) -> &str {
        match self {
            HostError::Bus(e) => e.code(),
            HostError::Store { code, .. } => code,
            HostError::Internal(_) => "internal",
        }
    }

    /// The bus error reason, or the storage code.
    pub fn reason(&self) -> &str {
        match self {
            HostError::Bus(e) => e.reason(),
            HostError::Store { code, .. } => code,
            HostError::Internal(_) => "invariant_violated",
        }
    }

    pub(crate) fn bus(e: &BusError) -> HostError {
        match to_api_error(e, ApiStage::Session) {
            Ok(api) => HostError::Bus(api),
            Err(x) => HostError::Internal(format!("{}/{}: {x}", e.code(), e.reason())),
        }
    }

    pub(crate) fn from_store(e: &StoreError) -> HostError {
        let holder = match e {
            StoreError::Locked(h) => h.clone(),
            StoreError::LockedElsewhere(h) => Some(h.clone()),
            _ => None,
        };
        HostError::Store {
            code: e.code().to_string(),
            detail: e.to_string(),
            holder,
            advice: fid_project_cmd::lifecycle::lock_advice(e),
        }
    }

    pub(crate) fn from_txn(e: &TxnError) -> HostError {
        match e {
            TxnError::Store(s) => HostError::from_store(s),
            other => HostError::Store {
                code: other.code().to_string(),
                detail: other.to_string(),
                holder: None,
                advice: None,
            },
        }
    }

    pub(crate) fn from_journal(e: &JournalError) -> HostError {
        HostError::Store { code: e.code().to_string(), detail: e.to_string(), holder: None, advice: None }
    }

    /// The same with what is damaged in the journal in `store`, if this is such an error.
    pub(crate) fn about_damage(mut self, store: &Store) -> HostError {
        if let HostError::Store { detail, .. } = &mut self {
            *detail = tell(store, invariant(detail), &Rest::Unsaid).detail().as_untrusted_str().to_string();
        }
        self
    }
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HostError::Bus(e) => write!(f, "{}/{}: {}", e.code(), e.reason(), e.detail()),
            HostError::Store { code, detail, .. } => write!(f, "{code}: {detail}"),
            HostError::Internal(d) => write!(f, "internal: {d}"),
        }
    }
}

impl std::error::Error for HostError {}

fn policy(reason: PolicyReason, detail: &str) -> HostError {
    HostError::bus(&BusError::Policy(reason, Detail::new(detail)))
}

fn invariant(detail: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(detail))
}

/// The refusal of a raw path (REQ-011).
fn raw_path_refused() -> HostError {
    policy(
        PolicyReason::RawPathRefused,
        "a raw path needs a human principal, or a person-confirmed upgrade recorded on the project's journal",
    )
}

/// The refusal of a raw path whose pending upgrade could not be recorded on the project's
/// journal: `raw_path_refused`, with the cause in the detail.
fn raw_path_refused_by(cause: &ApiError) -> HostError {
    policy(
        PolicyReason::RawPathRefused,
        &format!(
            "the person-confirmed upgrade could not be recorded on the project's journal ({}/{}: {})",
            cause.code(),
            cause.reason(),
            cause.detail()
        ),
    )
}

// ------------------------------------------------------------------ OS user and presence

/// A platform of [`PRESENCE_PROVIDERS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Platform {
    Linux,
    Macos,
    Windows,
    /// Any other target: no provider is ever listed for it.
    Other,
}

impl Platform {
    /// The platform this build runs on (a compile-time constant, never the environment).
    pub fn current() -> Platform {
        match std::env::consts::OS {
            "linux" => Platform::Linux,
            "macos" => Platform::Macos,
            "windows" => Platform::Windows,
            _ => Platform::Other,
        }
    }
}

/// The shipped `HumanPresence` implementations, by platform and type name (REQ-008, REQ-009).
/// Empty until an OS presence provider (TRUST.SIGN.UV or a PLAT presence check) is built, so a
/// confirmation fails closed everywhere.
pub const PRESENCE_PROVIDERS: &[(Platform, &str)] = &[];

/// The provider named `name` in [`PRESENCE_PROVIDERS`]. No provider is shipped.
fn provider_named(_name: &str) -> Option<Arc<dyn HumanPresence + Send + Sync>> {
    None
}

/// The presence provider [`PRESENCE_PROVIDERS`] lists for `platform`, or none (REQ-008).
pub fn presence_provider(platform: Platform) -> Option<Arc<dyn HumanPresence + Send + Sync>> {
    let (_, name) = PRESENCE_PROVIDERS.iter().find(|(p, _)| *p == platform)?;
    provider_named(name)
}

fn unauthenticated(detail: &str) -> BusError {
    BusError::Unauthenticated(UnauthenticatedReason::NoIdentity, Detail::new(detail))
}

#[cfg(unix)]
fn os_account() -> Result<String, BusError> {
    Ok(format!("uid:{}", rustix::process::getuid().as_raw()))
}

#[cfg(windows)]
fn os_account() -> Result<String, BusError> {
    fid_ctrl_acl::current_user_sid_string().map_err(|e| unauthenticated(&format!("process token user: {e}")))
}

#[cfg(not(any(unix, windows)))]
fn os_account() -> Result<String, BusError> {
    Err(unauthenticated("this platform has no OS account lookup"))
}

/// The OS user of the process (REQ-007): the SID of the Windows process token user, or
/// `uid:<n>` for the POSIX real user ID. A lookup failure is `unauthenticated/no_identity`.
pub fn process_os_user() -> Result<OsUser, BusError> {
    let account = os_account()?;
    OsUser::new(&account).map_err(|e| unauthenticated(&format!("OS account: {e:?}")))
}

/// The label of the process's port: `fid/<process id>` (REQ-016).
pub fn process_label() -> String {
    format!("fid/{}", std::process::id())
}

/// The port kind of a `fid` process with these arguments (REQ-016): `mcp` for `fid mcp`,
/// `cli` otherwise.
pub fn port_kind_for(args: &[String]) -> PortKind {
    if args.first().map(String::as_str) == Some("mcp") {
        PortKind::Mcp
    } else {
        PortKind::Cli
    }
}

/// Whether a project folder can have this name on every system (`CORE.BUS.POL.FS`).
pub fn is_folder_name(name: &str) -> bool {
    fid_bus::policy::fs::plain_segment(name)
}

/// The approved roots: the folders of the machine settings and those that the user has allowed (D-131). They
/// follow both files while the program runs. If the machine settings are not valid, or somebody else than an
/// administrator can change their file ([`fid_store::settings::FileStore::machine`]), there are none: every
/// handle is refused, with that reason (D-101).
pub fn roots_from_settings() -> Roots {
    match Administrator::read() {
        Ok(computer) => crate::folders::live_roots(&computer, crate::folders::user_file(), false),
        Err(why) => Roots::refused(&why.to_string()),
    }
}

/// Opens a JSON input in an approved import folder. The refusal is the text of the file policy, and says
/// who can approve a folder, or why the machine settings are not used, if there is none.
pub fn open_json_input(handle: &str) -> Result<std::fs::File, String> {
    let roots = roots_from_settings();
    fid_bus::policy::fs::open_json_input(&roots, handle)
        .map_err(|e| crate::lifecycle::with_first_root_hint(e, &roots).detail().as_untrusted_str().to_owned())
}

/// Opens a document of parameters in an approved import folder.
pub fn open_params(handle: &str) -> Result<std::fs::File, String> {
    const WHERE: &str = "it has to be a .json file in an approved import folder, such as root:incoming/params.json";
    let roots = roots_from_settings();
    fid_bus::policy::fs::open_json_input(&roots, handle).map_err(|e| match e {
        BusError::Precondition(_, why) if why.as_untrusted_str() == fid_bus::policy::fs::NO_FILE => {
            format!("there is no file {handle}")
        }
        BusError::Precondition(_, why) => why.as_untrusted_str().to_owned(),
        e @ BusError::Policy(PolicyReason::BadRoot, _) => {
            let why = crate::lifecycle::with_first_root_hint(e, &roots);
            format!("{WHERE}: {}", why.detail().as_untrusted_str())
        }
        _ => WHERE.to_owned(),
    })
}

/// The recording policy of the machine's settings; everything is refused when they cannot be read.
fn capture_policy(computer: &Administrator) -> RecordingPolicy {
    if computer.stop.is_some() || computer.not_read {
        return RecordingPolicy::default();
    }
    let Some(user) = user_config_dir(std::env::consts::OS, |k| std::env::var_os(k)) else {
        return RecordingPolicy::default();
    };
    let Ok(user) = FileStore::new(Scope::User, user) else { return RecordingPolicy::default() };
    RecordingPolicy::from_settings(&Sources { project: None, user: &user, machine: &computer.machine }).0
}

// ------------------------------------------------------------------ handles

/// The channel of the principal that resolves `root:` handles: a fresh `cli` session of the
/// host's OS user, never upgraded.
struct ResolveChannel {
    identity: Identity,
    key: SessionKey,
}

impl Channel for ResolveChannel {
    fn kind(&self) -> ChannelKind {
        ChannelKind::Cli
    }

    fn authenticated_identity(&self) -> Option<Identity> {
        Some(self.identity.clone())
    }

    fn session(&self) -> &SessionKey {
        &self.key
    }

    fn upgrade_grant(&self) -> Option<&UpgradeGrant> {
        None
    }
}

/// A `script` principal of `os_user`, for handle resolution only.
pub(crate) fn resolve_principal(os_user: &OsUser) -> Result<Principal, BusError> {
    let mut table = SessionTable::new();
    let label = SessionId::new("fid-compose/resolve").map_err(|e| invariant(&format!("session label: {e:?}")))?;
    let key = table.open_session(label)?;
    let mut identity = Identity::new(PrincipalId::from(os_user));
    identity.os_user = Some(os_user.clone());
    table.derive_principal(&ResolveChannel { identity, key })
}

// ------------------------------------------------------------------ the host

/// How [`InProcessHost::open_project`] names a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectRef {
    /// A `root:<root id>/<relative path>` handle below an approved root.
    Handle(String),
    /// A raw file-system path (REQ-011).
    RawPath(PathBuf),
}

/// What a session does with a project that is damaged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Damaged {
    /// It does not open.
    Refused,
    /// Its history can be looked at.
    History,
    /// What is left of it can be read.
    Rest,
}

/// The session host, the one port and, once opened, the project of a process (module docs).
pub struct InProcessHost {
    /// `None` once the port was closed because it could not leave a released project's bus.
    port: Option<LocalPort>,
    kind: PortKind,
    /// The refusal of every request once the port is closed.
    closed: ApiError,
    os_user: OsUser,
    no_project: Arc<LocalBus>,
    project: Option<ProjectGuard>,
    composition: Composition,
    roots: Roots,
    catalog_settings: Option<PathBuf>,
    /// Why only a few commands run.
    stop: Option<Stop>,
    machine_not_read: bool,
    machine_ignored: Vec<String>,
    display_units: (Units, Vec<String>),
    /// Whether there is a way to confirm that a person is present.
    asks_a_person: bool,
    /// Whether opened projects go on the list of recent ones.
    remembers: bool,
    desk: Box<dyn RunDesk>,
    damaged: Damaged,
    /// The next project is opened for `journal.accept_loss@1`.
    accepts_loss: bool,
    /// What the desk shares with the port, if the runs go on beside the session: those of an agent do.
    beside: Option<Shared>,
    patience: Duration,
}

impl fmt::Debug for InProcessHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InProcessHost")
            .field("port", &self.port)
            .field("project", &self.project)
            .field("roots", &self.roots.len())
            .finish_non_exhaustive()
    }
}

/// The shipped composition, with the recording policy of this machine.
pub(crate) fn shipped() -> Result<Composition, HostError> {
    let computer = Administrator::read()?;
    let composition = Composition::workspace().map_err(|e| HostError::bus(&e))?;
    Ok(composition.with_capture_policy(capture_policy(&computer)))
}

/// Whether a person has confirmed that they are at `port`. The window of the app only claims one.
fn confirmed(port: &LocalPort) -> bool {
    port.principal().is_ok_and(|p| p.rights() == PrincipalKind::Human)
}

impl InProcessHost {
    /// The host of this process (REQ-007, REQ-008, REQ-016): the OS user of the process, the
    /// provider [`PRESENCE_PROVIDERS`] lists for the platform (none today), the shipped
    /// [`Composition`], the approved roots of the settings, and one port of `kind` on the
    /// no-project bus, labelled `fid/<process id>`.
    ///
    /// If the machine file is there and is not used, every command is refused with the reason but those
    /// that a person needs to see and mend that (`PLAT.DEPLOY.MCONF`), and no project opens
    /// ([`crate::MACHINE_SETTINGS_ERROR`]).
    pub fn for_process(kind: PortKind) -> Result<InProcessHost, HostError> {
        InProcessHost::of_process(kind, None, shipped()?)
    }

    /// The host of a process that serves the agent `client`, as the person who configured it named
    /// it: [`InProcessHost::for_process`] with an `mcp` port whose commits go to
    /// `agent/<client>/<n>` (CORE.BUS.ROUTE).
    pub fn for_agent(client: &str) -> Result<InProcessHost, HostError> {
        InProcessHost::for_agent_over(client, shipped()?)
    }

    /// [`InProcessHost::for_agent`] over a composition that is made already.
    pub(crate) fn for_agent_over(client: &str, composition: Composition) -> Result<InProcessHost, HostError> {
        InProcessHost::of_process(PortKind::Mcp, Some(client), composition)
    }

    fn of_process(
        kind: PortKind,
        agent: Option<&str>,
        mut composition: Composition,
    ) -> Result<InProcessHost, HostError> {
        let computer = Administrator::read()?;
        let os_user = process_os_user().map_err(|e| HostError::bus(&e))?;
        let presence = presence_provider(Platform::current());
        let host = SessionHost::new(os_user, presence, Box::new(SystemUpgradeClock)).map_err(|e| HostError::bus(&e))?;
        // `user_config_dir` names the settings file; what is kept beside it goes in its folder.
        let user = user_config_dir(std::env::consts::OS, |key| std::env::var_os(key));
        if kind == PortKind::Cli {
            composition.set_one_command();
        }
        let roots = crate::folders::live_roots(&computer, user.clone(), kind == PortKind::Mcp);
        let mut session = InProcessHost::build(Arc::new(host), kind, agent, roots, composition)?;
        if let Some(folder) = user.as_deref().and_then(Path::parent) {
            session.catalog_settings = Some(folder.join("catalog-settings"));
            session.set_recent_projects(folder.join(crate::lifecycle::RECENT_FILE))?;
        }
        // Without a folder of the user nothing of theirs is stored, but what the administrator says counts.
        let files = SettingsFiles::of_computer(user, &computer).map_err(|e| HostError::bus(&e))?;
        session.composition.set_catalog_path(files.catalog_path());
        session.display_units = files.display_units().unwrap_or_else(|why| (Units::default(), vec![why]));
        session = session.with_settings_files(files)?;
        session.stop = computer.stop;
        session.machine_not_read = computer.not_read;
        session.machine_ignored = computer.ignored;
        Ok(session)
    }

    /// Lets `journal.replay_verify@1` start `program` as its worker, which must be `fid` of the same
    /// build. Without it the command is refused. Call it before a project is opened.
    pub fn with_verifier(mut self, program: PathBuf) -> InProcessHost {
        self.composition.set_verifier(program);
        self
    }

    /// Opens a project for reading also if its state cannot be read because it is damaged. The history can then
    /// be checked and listed, and every other command that needs the project says what is damaged (D-134).
    pub fn reading_damaged(mut self) -> InProcessHost {
        self.damaged = Damaged::History;
        self
    }

    /// Opens a project for writing also if its last entries are lost. Only for a session that runs
    /// `journal.accept_loss@1` and nothing else: any other entry would cover the loss.
    pub fn accepting_a_loss(&mut self) {
        self.accepts_loss = true;
    }

    /// Reads what is left of a damaged project (D-134, part 3). Only for somebody who has asked for it and is
    /// told what [`HostTransport::take_warnings`] says: the answers themselves do not say that something is
    /// missing.
    pub fn reading_the_rest(&mut self) {
        self.damaged = Damaged::Rest;
    }

    /// A host over a given session host, roots and composition, with one port of `kind` on the
    /// no-project bus labelled `fid/<process id>`. The desktop app passes its own session host
    /// (with its listed provider); tests pass fakes.
    pub fn with_host(
        host: Arc<SessionHost>,
        kind: PortKind,
        roots: Roots,
        composition: Composition,
    ) -> Result<InProcessHost, HostError> {
        InProcessHost::build(host, kind, None, roots, composition)
    }

    /// [`InProcessHost::with_host`] with the port of the agent `client` ([`InProcessHost::for_agent`]).
    pub fn with_agent(
        host: Arc<SessionHost>,
        client: &str,
        roots: Roots,
        composition: Composition,
    ) -> Result<InProcessHost, HostError> {
        InProcessHost::build(host, PortKind::Mcp, Some(client), roots, composition)
    }

    fn build(
        host: Arc<SessionHost>,
        kind: PortKind,
        agent: Option<&str>,
        roots: Roots,
        composition: Composition,
    ) -> Result<InProcessHost, HostError> {
        let hidden = kind == PortKind::Mcp && roots.refusal().is_some();
        let roots = if hidden { Roots::refused(crate::managed::FOR_AN_AGENT) } else { roots };
        let mut composition = composition.with_roots(roots.clone());
        composition.set_port(kind);
        let no_project = composition.no_project_bus().map_err(|e| HostError::bus(&e))?;
        let asks_a_person = host.asks_a_person();
        let label =
            SessionId::new(&process_label()).map_err(|e| HostError::bus(&invariant(&format!("port label: {e:?}"))))?;
        let port = match agent {
            Some(client) => {
                let client = ClientId::new(client).map_err(|e| {
                    let detail = Detail::new(&format!("the agent name: {}", e.code()));
                    HostError::bus(&BusError::Validation(ValidationReason::Name, detail))
                })?;
                host.open_agent(label, client, Arc::clone(&no_project))
            }
            None => host.open(kind, label, Arc::clone(&no_project)),
        }
        .map_err(HostError::Bus)?;
        let beside = agent.map(|_| Shared::default());
        let os_user = OsUser::new(&port.channel().identity)
            .map_err(|e| HostError::bus(&invariant(&format!("port identity: {e:?}"))))?;
        let closed = to_api_error(&invariant(PORT_CLOSED), ApiStage::Session)
            .map_err(|e| HostError::Internal(format!("closed-port error: {e}")))?;
        Ok(InProcessHost {
            port: Some(port),
            kind,
            closed,
            os_user,
            no_project,
            project: None,
            composition,
            roots,
            catalog_settings: None,
            stop: None,
            machine_not_read: false,
            machine_ignored: Vec::new(),
            display_units: Default::default(),
            asks_a_person,
            remembers: false,
            damaged: Damaged::Refused,
            accepts_loss: false,
            desk: beside.clone().map_or_else(|| Box::new(Quiet) as Box<dyn RunDesk>, |shared| Box::new(shared)),
            beside,
            patience: PATIENCE,
        })
    }

    /// What the command line adds to a refusal. A folder is named by its handle and not by its path.
    pub(crate) fn advice(&self) -> Advice {
        let folder = |root: &Root| {
            let what = if root.kind() == RootKind::Export { "for reading and writing" } else { "for reading" };
            format!("root:{}/ ({what})", root.id().as_str())
        };
        // With settings that are not used, the reason is said elsewhere, and it is not that there is none.
        let known = self.roots.refusal().is_none();
        Advice { folders: known.then(|| self.roots.iter().map(folder).collect()), asks_a_person: self.asks_a_person }
    }

    /// Whether no command runs but those that show a person why ([`InProcessHost::for_process`]).
    pub fn is_stopped(&self) -> bool {
        self.stop.is_some()
    }

    /// The refusal of whatever changes something, while [`InProcessHost::is_stopped`].
    pub(crate) fn check_running(&self) -> Result<(), ApiError> {
        match self.stop.as_ref().map(|s| s.error(self.kind)) {
            Some(HostError::Store { detail, .. }) => {
                let refused = BusError::Precondition(PreconditionReason::False, Detail::new(&detail));
                Err(to_api_error(&refused, ApiStage::Session).unwrap_or_else(|_| self.closed.clone()))
            }
            _ => Ok(()),
        }
    }

    /// The units in which the user of this process reads results, and what to tell them if a setting of
    /// these is not used.
    pub fn display_units(&self) -> (Units, &[String]) {
        (self.display_units.0, &self.display_units.1)
    }

    /// What in the machine settings is ignored, for a person to read.
    pub fn machine_ignored(&self) -> &[String] {
        &self.machine_ignored
    }

    /// Whether there is a machine file on a system where none is read yet (Windows, D-101): whoever
    /// wrote it has to be told that it locks nothing.
    pub fn machine_file_not_read(&self) -> bool {
        self.machine_not_read
    }

    /// Who watches the programs this session runs and answers their operator steps; default:
    /// nobody, so a program stops at an operator step.
    pub fn with_run_desk(mut self, desk: Box<dyn RunDesk>) -> Self {
        self.desk = desk;
        self.beside = None;
        self
    }

    /// How long a call of an agent waits for a run before it is answered with how far the run is.
    pub fn with_patience(mut self, patience: Duration) -> Self {
        self.patience = patience;
        self
    }

    /// The principal kind the bus derives for the port now; for a closed port, the kind before
    /// any upgrade (never `human`).
    pub fn principal_kind(&self) -> PrincipalKind {
        self.port.as_ref().map_or_else(|| channel_kind(self.kind).base_kind(), BusPort::principal_kind)
    }

    /// The port's channel (for a closed port: its kind and OS user, no session).
    pub fn channel(&self) -> ChannelInfo {
        self.port.as_ref().map_or_else(
            || ChannelInfo { kind: self.kind, identity: self.os_user.as_str().to_string(), session: String::new() },
            BusPort::channel,
        )
    }

    /// Select an existing proposal in this session for implicit ghost
    /// previews. Only a trusted host can supply this binding. The registry
    /// handler resolves its head afresh, and attaching a bus clears it.
    pub fn set_review_branch(&mut self, branch: Option<fid_journal::branch::BranchName>) -> Result<(), HostError> {
        if self.project.is_none() || branch.as_ref().is_some_and(|b| b.owner() != fid_journal::branch::Owner::Agent) {
            return Err(HostError::bus(&BusError::Precondition(
                PreconditionReason::False,
                Detail::new("review requires an open project and an agent branch"),
            )));
        }
        let port = self.port.as_mut().ok_or_else(|| HostError::Bus(self.closed.clone()))?;
        port.set_review_branch(branch);
        Ok(())
    }

    /// Whether the port is still open.
    pub fn is_port_open(&self) -> bool {
        self.port.is_some()
    }

    /// Puts the projects that this host opens on the user's list of recent projects, as
    /// `project.open_project@1` does. For an application in which a person opens them; a command that
    /// names its project with every call does not.
    pub fn remembering(mut self) -> Self {
        self.remembers = true;
        self
    }

    /// The folder of this user for what a window keeps of the projects that a person opens: beside the list of the
    /// recent ones, and like that only for a host that remembers them.
    pub fn window_folder(&self) -> Option<PathBuf> {
        let list = self.composition.recent_projects().filter(|_| self.remembers)?;
        Some(list.parent()?.join("window"))
    }

    /// Where the approved folders are.
    pub fn places(&self) -> crate::Places {
        crate::Places::of(&self.roots)
    }

    /// The names of the folders in which projects can be made, as they were approved.
    pub fn export_roots(&self) -> Vec<String> {
        self.roots_of(fid_bus::policy::fs::RootKind::Export)
    }
    /// The names of the folders from which files can be imported.
    pub fn import_roots(&self) -> Vec<String> {
        self.roots_of(fid_bus::policy::fs::RootKind::Import)
    }
    fn roots_of(&self, kind: fid_bus::policy::fs::RootKind) -> Vec<String> {
        self.roots.iter().filter(|r| r.kind() == kind).map(|r| r.id().as_str().to_string()).collect()
    }

    /// Whether a project is open.
    pub fn has_project(&self) -> bool {
        self.project.is_some()
    }

    /// The `<n>` that the first commit of the agent `client` gives its branch
    /// `agent/<client>/<n>` in the open project (REQ-CORE.BUS.ROUTE-001); 1 with none open.
    pub fn next_agent_branch(&self, client: &str) -> Result<u64, HostError> {
        let names = match &self.project {
            Some(project) => project.branch_names().map_err(|e| HostError::bus(&e))?,
            None => Vec::new(),
        };
        let client = reduce_client_name(client).map_err(|e| HostError::bus(&e))?;
        next_agent_branch_number(&client, names.iter().map(String::as_str)).map_err(|e| HostError::bus(&e))
    }

    /// The majors that run on the no-project bus, as `name@major`.
    pub fn runs_without_project(&self) -> Result<BTreeSet<String>, HostError> {
        let mut ids = self.composition.wired_free().map_err(|e| HostError::bus(&e))?;
        if self.catalog_settings.is_some() {
            ids.extend(crate::inspection::SETTINGS_COMMANDS.map(String::from));
            ids.extend(crate::folders::WRITES.map(String::from));
        }
        Ok(ids)
    }

    /// Keeps the user's recent projects in the file `path` (`CORE.PRJ.CONT.LIFE` REQ-006), which
    /// the embedding host supplies; no parameter can name it. Only before the session is used.
    pub fn with_recent_projects(mut self, path: PathBuf) -> Result<Self, HostError> {
        self.set_recent_projects(path)?;
        Ok(self)
    }

    /// The settings files of the user and the computer. The embedding host supplies them; no
    /// parameter can name one. Only before the session is used. Changes also need the user's own
    /// journal ([`InProcessHost::with_catalog_settings`]).
    pub fn with_settings_files(mut self, files: SettingsFiles) -> Result<Self, HostError> {
        let files = files.with_journal(self.catalog_settings.clone());
        self.composition.set_settings(Some(Arc::new(files)));
        self.compose_again()?;
        Ok(self)
    }

    fn set_recent_projects(&mut self, path: PathBuf) -> Result<(), HostError> {
        self.composition.set_recent_projects(path);
        self.compose_again()
    }

    /// The bus without a project was composed before a file was known.
    fn compose_again(&mut self) -> Result<(), HostError> {
        let bus = self.composition.no_project_bus().map_err(|e| HostError::bus(&e))?;
        if self.project.is_none() {
            let port = self.port.as_mut().ok_or_else(|| HostError::Bus(self.closed.clone()))?;
            port.attach(Arc::clone(&bus)).map_err(HostError::Bus)?;
        }
        self.no_project = bus;
        Ok(())
    }

    /// The embedding host supplies its trusted per-user settings directory.
    /// There is no command parameter that can override this location.
    pub fn with_catalog_settings(mut self, directory: PathBuf) -> Self {
        self.composition.set_catalog_path(Ok(directory.with_extension("sqlite")));
        self.catalog_settings = Some(directory);
        self
    }

    /// Asks the session host to confirm a person for the port (CORE.BUS.PORT). With no project
    /// open the confirmation stays pending; opening a project records it (REQ-014).
    pub fn confirm_human(&mut self) -> Result<(), ApiError> {
        match self.port.as_mut() {
            Some(port) => port.confirm_human(),
            None => Err(self.closed.clone()),
        }
    }

    /// Opens `project` in `mode` and moves the port to its bus (module docs; REQ-010 ..
    /// REQ-012, REQ-014).
    pub fn open_project(&mut self, project: ProjectRef, mode: OpenMode) -> Result<(), HostError> {
        let folder = match &project {
            ProjectRef::Handle(handle) => self.roots.path_of(handle),
            ProjectRef::RawPath(path) => Some(path.clone()),
        };
        let places = folder.as_deref().map(|folder| ("the project".to_owned(), folder));
        self.open(project, mode).map_err(|e| crate::room::of_opening(e, places.as_slice()))
    }

    fn open(&mut self, project: ProjectRef, mode: OpenMode) -> Result<(), HostError> {
        if self.project.is_some() {
            return Err(HostError::bus(&BusError::Precondition(
                PreconditionReason::False,
                Detail::new("a project is already open"),
            )));
        }
        if let Some(stop) = &self.stop {
            return Err(stop.error(self.kind));
        }
        let Some(port) = self.port.as_ref() else { return Err(HostError::Bus(self.closed.clone())) };
        let raw = matches!(project, ProjectRef::RawPath(_));
        if raw && !confirmed(port) && !port.has_pending_upgrade() {
            return Err(raw_path_refused());
        }
        if self.accepts_loss && port.has_pending_upgrade() {
            // The confirmation would be an entry, and that would take the place of the first lost one.
            return Err(HostError::bus(&BusError::Precondition(
                PreconditionReason::False,
                Detail::new(
                    "a loss is accepted without a confirmation, which would be an entry itself and cover the loss; \
                     leave out --confirm-human and name the project by its handle, such as root:work/housing",
                ),
            )));
        }
        let opened = match &project {
            ProjectRef::Handle(handle) => self.open_handle(handle, mode)?,
            ProjectRef::RawPath(path) => {
                let text = path.as_os_str();
                if !path.is_absolute() || text.len() > MAX_RAW_PATH_BYTES {
                    return Err(policy(
                        PolicyReason::BadHandle,
                        "a raw path must be absolute and at most 32 767 bytes",
                    ));
                }
                OpenedProject::open(path, mode)?
            }
        };
        let (uuid, found) = opened.lock_warnings();
        self.composition.warnings().lock_taken(uuid, found);
        let store = opened.scan_store();
        let read = (mode == OpenMode::Read).then_some(self.damaged);
        let composed = if self.accepts_loss && mode == OpenMode::Write {
            self.composition.compose_with_a_lost_end(opened)
        } else {
            self.composition.compose_project(opened)
        };
        let composed = composed.or_else(|e| match read {
            Some(Damaged::Rest) if matches!(e, BusError::Internal(..)) => {
                match self.composition.rest_of(Arc::clone(&store)) {
                    Ok((composed, said)) => {
                        self.composition.warnings().damaged(said);
                        Ok(composed)
                    }
                    // Then its history is all that is left.
                    Err(why) => self.composition.unreadable_project(Arc::clone(&store), e, Rest::None(why)),
                }
            }
            Some(Damaged::History | Damaged::Rest) => {
                self.composition.unreadable_project(Arc::clone(&store), e, Rest::Unasked)
            }
            _ => Err(tell(&store, e, if self.accepts_loss { &Rest::Accepting } else { &Rest::Unsaid })),
        });
        let (bus, guard) = composed.map_err(|e| HostError::bus(&e))?.into_parts();
        let Some(port) = self.port.as_mut() else { return Err(HostError::Bus(self.closed.clone())) };
        // Attach before the transport is handed out: a pending upgrade is recorded first. A
        // failed attach leaves the port on the no-project bus; the project is released.
        if let Err(e) = port.attach(bus) {
            drop(guard);
            return Err(if raw { raw_path_refused_by(&e) } else { HostError::Bus(e) });
        }
        if raw && !confirmed(port) {
            // The confirmation could not be recorded on this project's journal: give nothing.
            let back = port.attach(Arc::clone(&self.no_project));
            if back.is_err() {
                // The port cannot leave the project's bus: close it, so that it neither calls
                // the project nor keeps it (and its lock) open.
                if let Some(port) = self.port.take() {
                    port.close();
                }
            }
            drop(guard);
            return Err(raw_path_refused());
        }
        self.project = Some(guard);
        if let (true, ProjectRef::Handle(handle), Some(path)) =
            (self.remembers, &project, self.composition.recent_projects())
        {
            crate::lifecycle::remember(path, handle, &store);
        }
        Ok(())
    }

    /// Whether changes that are not part of the database yet lie beside it. A database that does not
    /// check out may then belong to other changes, so it is not certain that it is damaged. False too
    /// where the folder cannot be asked.
    pub fn has_unmerged_changes(&self, handle: &str) -> bool {
        let Ok(def) = fid_project_cmd::lifecycle::open_project_def() else { return false };
        let Ok(principal) = resolve_principal(&self.os_user) else { return false };
        let folder = resolve_folder(&principal, &def, "source", handle, &self.roots).and_then(|t| t.open_project());
        let Ok(folder) = folder else { return false };
        let file = std::fs::symlink_metadata(folder.folder_path().join(DB_COMPANIONS[0]));
        file.is_ok_and(|m| m.is_file() && m.len() > 0)
    }

    /// Resolves `handle` through the approved roots and opens the project folder in `mode`.
    fn open_handle(&self, handle: &str, mode: OpenMode) -> Result<OpenedProject, HostError> {
        let def = fid_project_cmd::lifecycle::open_project_def()
            .map_err(|e| HostError::bus(&invariant(&format!("project.open_project@1: {e}"))))?;
        let principal = resolve_principal(&self.os_user).map_err(|e| HostError::bus(&e))?;
        let folder = resolve_folder(&principal, &def, "source", handle, &self.roots)
            .and_then(|t| t.open_project())
            .map_err(|e| HostError::bus(&crate::lifecycle::with_first_root_hint(e, &self.roots)))?;
        match mode {
            OpenMode::Read => {
                let store = Store::open_at(&folder, OpenMode::Read).map_err(|e| HostError::from_txn(&e))?;
                Ok(OpenedProject::read_only(store))
            }
            OpenMode::Write => {
                if folder.read_only() {
                    return Err(policy(PolicyReason::BadRoot, "the project is in an import root and opens read-only"));
                }
                let (location, lock) =
                    ProjectLocation::open_at(&folder, OpenMode::Write).map_err(|e| HostError::from_store(&e))?;
                let lock = lock.ok_or_else(|| HostError::from_store(&StoreError::LockLost))?;
                OpenedProject::writable(location, lock, folder.folder_path())
            }
        }
    }

    /// Hands out the transport (REQ-013, REQ-014): the in-process transport over the port,
    /// then the project guard.
    pub fn into_transport(self) -> HostTransport {
        let warnings = self.composition.warnings().clone();
        let (beside, lost, patience) = (self.beside.clone(), self.closed.clone(), self.patience);
        let (port, closed, project) = self.split();
        let control = port.as_ref().map(|p| p.control.clone()).unwrap_or_default();
        let (port, control): (Box<dyn BusPort + Send>, _) = match (port, beside) {
            (Some(port), Some(shared)) => {
                let port = AgentPort::new(Box::new(port), shared, control, lost, patience);
                let control = port.control();
                (Box::new(port), control)
            }
            (Some(port), None) => (Box::new(port), control),
            (None, _) => (Box::new(closed), control),
        };
        HostTransport {
            transport: InProcTransport::new(port, Box::new(SystemKeySource::new())),
            control,
            project,
            warnings,
        }
    }

    /// Hands out the port itself, for a surface that calls in process and waits for each answer
    /// (`VIZ.SHELL.DOCK.WINDOW`). It keeps the project open, as the transport does.
    pub fn into_port(self) -> HostPort {
        let warnings = self.composition.warnings().clone();
        let (port, closed, project) = self.split();
        let canceller = port.as_ref().map(|p| p.control.clone()).unwrap_or_default();
        let port: Box<dyn BusPort + Send> = match port {
            Some(port) => Box::new(port),
            None => Box::new(closed),
        };
        HostPort { port, canceller, messages: HostMessages(warnings), _project: project }
    }

    /// The namespace of the open project, under which its viewports are published
    /// ([`crate::Displays::frame`]).
    pub fn project_namespace(&self) -> Option<fid_project::Uuid> {
        self.project.as_ref().map(ProjectGuard::namespace)
    }

    /// The frames that viewport commands publish for the surface of this process.
    pub fn displays(&self) -> crate::Displays {
        self.composition.free_parts().displays.clone()
    }

    pub(crate) fn into_settings_transport(self) -> Result<HostTransport, HostError> {
        if let Some(stop) = &self.stop {
            return Err(stop.error(self.kind));
        }
        let warnings = self.composition.warnings().clone();
        let (port, closed, project) = self.split();
        let mut port = port.ok_or(HostError::Bus(closed.error))?;
        let bus = port.settings_bus()?;
        port.port.attach(bus).map_err(HostError::Bus)?;
        port.on_settings = true;
        port.stays = true;
        Ok(HostTransport {
            control: port.control.clone(),
            transport: InProcTransport::new(Box::new(port), Box::new(SystemKeySource::new())),
            project,
            warnings,
        })
    }

    fn split(self) -> (Option<ScopedPort>, ClosedPort, Option<ProjectGuard>) {
        let InProcessHost {
            port,
            kind,
            closed,
            os_user,
            project,
            composition,
            no_project,
            catalog_settings,
            stop,
            desk,
            roots,
            ..
        } = self;
        let ordinary = project.as_ref().and_then(ProjectGuard::current_bus).unwrap_or(no_project);
        let open = project.as_ref().and_then(ProjectGuard::open).filter(|p| p.is_writable());
        let unavailable = ClosedPort { kind, identity: os_user.as_str().to_string(), error: closed.clone() };
        let scoped = port.map(|port| ScopedPort {
            port,
            ordinary,
            open,
            composition,
            directory: catalog_settings,
            roots,
            settings: None,
            on_settings: false,
            control: CallControl::default(),
            stays: false,
            stop,
            desk,
            unavailable: closed,
        });
        (scoped, unavailable, project)
    }
}

// The same authenticated port routes catalog commands to a dedicated user
// journal. LocalPort::attach retains its cross-journal elevation checks.
// Keep both guards until the session ends, dropping the port first.
struct ScopedPort {
    port: LocalPort,
    ordinary: Arc<LocalBus>,
    /// The open project, if it can be written: what a program runs on.
    open: Option<Arc<OpenProject>>,
    composition: Composition,
    directory: Option<PathBuf>,
    roots: Roots,
    settings: Option<crate::compose::ComposedProject>,
    on_settings: bool,
    /// What other threads may do with the call that runs.
    control: CallControl,
    /// The whole session is one on the user's journal, for a person who confirmed there.
    stays: bool,
    stop: Option<Stop>,
    desk: Box<dyn RunDesk>,
    unavailable: ApiError,
}

impl ScopedPort {
    fn settings_bus(&mut self) -> Result<Arc<LocalBus>, HostError> {
        if let Some(s) = &self.settings {
            return Ok(s.bus().clone());
        }
        let root = self
            .directory
            .as_ref()
            .filter(|p| p.is_absolute())
            .ok_or_else(|| HostError::Internal("user settings directory unavailable".into()))?;
        let places = [("your settings".to_owned(), root.as_path())];
        let opened = open_settings(root).map_err(|e| crate::room::of_opening(e, &places))?;
        let settings = self.composition.compose_user_journal(opened).map_err(|e| HostError::bus(&e))?;
        let bus = settings.bus().clone();
        self.settings = Some(settings);
        Ok(bus)
    }
}

impl ScopedPort {
    /// Moves the port back to the project, or to none.
    fn on_ordinary(&mut self) -> Result<(), ApiError> {
        if self.on_settings {
            self.port.attach(self.ordinary.clone())?;
            self.on_settings = false;
        }
        Ok(())
    }
}

impl BusPort for ScopedPort {
    fn channel(&self) -> ChannelInfo {
        self.port.channel()
    }
    fn principal_kind(&self) -> PrincipalKind {
        self.port.principal_kind()
    }
    fn confirm_human(&mut self) -> Result<(), ApiError> {
        self.port.confirm_human()
    }
    fn call_cancellable(&mut self, call: &BusCall, cancel: Arc<dyn CancelFlag>) -> ApiReply {
        match self.answer(call, cancel) {
            ApiReply::Failed(error) => {
                let project = self.open.as_ref().map(|open| ("the project".to_owned(), open.folder()));
                let settings = self.directory.as_deref().map(|folder| ("your settings".to_owned(), folder));
                let named = crate::room::named_folders(&call.params);
                let roots = self.roots.iter().filter(|root| named.contains(root.id().as_str()));
                let roots = roots.map(|root| (format!("the folder root:{}/", root.id()), root.path()));
                let places: Vec<_> = project.into_iter().chain(settings).chain(roots).collect();
                ApiReply::Failed(crate::room::of_call(error, &places, crate::runs::is_run(call)))
            }
            reply => reply,
        }
    }
}

impl ScopedPort {
    fn answer(&mut self, call: &BusCall, cancel: Arc<dyn CancelFlag>) -> ApiReply {
        let _entered = self.control.enter();
        // Whoever announced the call may stop it, and so may whoever makes it.
        let cancel = self.control.or(cancel);
        if let Some(refused) =
            self.stop.as_ref().and_then(|s| s.refuses(call.command.as_str(), self.port.channel().kind))
        {
            return ApiReply::Failed(
                to_api_error(&refused, ApiStage::Route).unwrap_or_else(|_| self.unavailable.clone()),
            );
        }
        let changes = crate::settings::goes_to_the_user(call, self.port.principal_kind());
        // The catalog belongs to the person and holds the results of every project they registered. An agent
        // works in the one project it was started for: its call stays there, where the bus does not know
        // the command (D-035).
        let user = self.port.principal_kind() != PrincipalKind::Agent
            && crate::inspection::SETTINGS_COMMANDS.contains(&call.command.as_str())
            || changes;
        // What is refused, and a dry run, are answered where nothing is opened or made for them. The folders
        // of the user are for everybody whom the user lets work here (D-131), also beside a project that is
        // open for reading, whose bus would refuse them.
        if changes && !self.stays && !crate::folders::WRITES.contains(&call.command.as_str()) {
            let dry =
                self.on_ordinary().and_then(|()| match self.port.call(&BusCall { dry_run: true, ..call.clone() }) {
                    ApiReply::Failed(error) => Err(error),
                    reply => Ok(reply),
                });
            match dry {
                Err(error) => return ApiReply::Failed(error),
                Ok(reply) if call.dry_run => return reply,
                Ok(_) => {}
            }
        }
        if user != self.on_settings {
            let bus = if user {
                match self.settings_bus() {
                    Ok(bus) => bus,
                    Err(HostError::Bus(error)) => return ApiReply::Failed(error),
                    Err(error) => {
                        let failure = BusError::Internal(InternalReason::Storage, Detail::new(&error.to_string()));
                        return ApiReply::Failed(
                            to_api_error(&failure, ApiStage::Session).unwrap_or_else(|_| self.unavailable.clone()),
                        );
                    }
                }
            } else {
                self.ordinary.clone()
            };
            if let Err(error) = self.port.attach(bus) {
                return ApiReply::Failed(error);
            }
            self.on_settings = user;
        }
        if let Some(open) = self.open.as_ref().filter(|_| crate::runs::is_run(call)) {
            let ran = crate::runs::run(
                &self.composition,
                open,
                &self.ordinary,
                &mut self.port,
                self.desk.as_mut(),
                (call, &self.control, cancel),
            );
            return ran.unwrap_or_else(|e| {
                ApiReply::Failed(to_api_error(&e, ApiStage::Handler).unwrap_or_else(|_| self.unavailable.clone()))
            });
        }
        let (live, policy) = self.composition.recording();
        let reply = crate::capture::session::call(&mut self.port, live, policy, (call, cancel));
        let mut failed = Vec::new();
        for next in crate::capture::attachments(call, &reply) {
            if let ApiReply::Failed(error) = self.port.call(&next) {
                failed.push(format!("{}: {}", error.reason(), error.detail()));
            }
        }
        let reply = crate::capture::session::unattached(reply, &failed);
        // Only one program at a time has the user's journal open. An app or an assistant that runs all day
        // must not keep it. If the port cannot go back now, the next call says so: what this one did stays done.
        if self.on_settings && !self.stays && self.on_ordinary().is_ok() {
            self.settings = None;
        }
        reply
    }
}

/// The detail of every request on a closed port.
const PORT_CLOSED: &str = "the port was closed: it could not leave a released project's bus";

/// What a closed port's transport calls: it runs nothing, is never `human`, and refuses every
/// call and upgrade.
struct ClosedPort {
    kind: PortKind,
    identity: String,
    error: ApiError,
}

impl BusPort for ClosedPort {
    fn channel(&self) -> ChannelInfo {
        ChannelInfo { kind: self.kind, identity: self.identity.clone(), session: String::new() }
    }

    fn principal_kind(&self) -> PrincipalKind {
        channel_kind(self.kind).base_kind()
    }

    fn confirm_human(&mut self) -> Result<(), ApiError> {
        Err(self.error.clone())
    }

    fn call_cancellable(&mut self, _: &BusCall, _: Arc<dyn CancelFlag>) -> ApiReply {
        ApiReply::Failed(self.error.clone())
    }
}

/// The port of an [`InProcessHost`] and the project it holds. Dropping it closes the port first
/// and then releases the project and its lock (REQ-013): fields drop in declaration order.
pub struct HostPort {
    port: Box<dyn BusPort + Send>,
    canceller: CallControl,
    messages: HostMessages,
    _project: Option<ProjectGuard>,
}

/// What the user of this process has to know and no answer says, such as that the lock of a program that
/// has ended was taken over. It is for the person at the computer: a front end shows it, and gives it to no
/// agent.
#[derive(Debug, Clone, Default)]
pub struct HostMessages(Warnings);

impl HostMessages {
    /// What has come since the last call.
    pub fn take(&self) -> Vec<String> {
        self.0.take()
    }
}

impl HostPort {
    /// What this host has to tell its user, now and after later calls.
    pub fn messages(&self) -> HostMessages {
        self.messages.clone()
    }
    /// What cancels a call of this port from another thread.
    pub fn canceller(&self) -> CallControl {
        self.canceller.clone()
    }
}

impl fmt::Debug for HostPort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostPort").finish_non_exhaustive()
    }
}

impl BusPort for HostPort {
    fn channel(&self) -> ChannelInfo {
        self.port.channel()
    }
    fn principal_kind(&self) -> PrincipalKind {
        self.port.principal_kind()
    }
    fn confirm_human(&mut self) -> Result<(), ApiError> {
        self.port.confirm_human()
    }
    fn call_cancellable(&mut self, call: &BusCall, cancel: Arc<dyn CancelFlag>) -> ApiReply {
        self.port.call_cancellable(call, cancel)
    }
}

/// The transport a surface gets (REQ-013): the `AUTO.SURF.INPROC` transport over the port and
/// the project it holds. Dropping it closes the port first and then releases the project and
/// its lock: fields drop in declaration order.
pub struct HostTransport {
    transport: InProcTransport,
    control: CallControl,
    project: Option<ProjectGuard>,
    warnings: Warnings,
}

impl fmt::Debug for HostTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostTransport").field("transport", &self.transport).field("project", &self.project).finish()
    }
}

impl HostTransport {
    /// The call that this transport runs, for other threads.
    pub fn control(&self) -> CallControl {
        self.control.clone()
    }

    /// The principal kind the bus derives for the port now (never set by the transport).
    pub fn principal_kind(&self) -> PrincipalKind {
        self.transport.principal_kind()
    }

    /// The port's channel.
    pub fn channel(&self) -> ChannelInfo {
        self.transport.channel()
    }

    /// Forwards a confirmation request to the port.
    pub fn confirm_human(&mut self) -> Result<(), ApiError> {
        self.transport.confirm_human()
    }

    /// Whether a project is open.
    pub fn has_project(&self) -> bool {
        self.project.is_some()
    }

    /// Ends the journal session of the open project with its `close` checkpoint (D-077). A drop does the
    /// same, but hides a failure. The project is released with this transport and not before: its port
    /// reads the database until then, and if a reader is the last to leave, the commits stay in SQLite's
    /// log, as after a crash.
    pub fn close(&mut self) -> Result<(), HostError> {
        self.project.as_mut().map_or(Ok(()), |project| project.checkpoint().map(|_| ()))
    }

    /// Whether the project is damaged and only its history can be read.
    pub(crate) fn is_unreadable(&self) -> bool {
        self.warnings.is_unreadable()
    }

    /// Whether the last commits of the project are lost with the log of its database.
    pub(crate) fn log_lost(&self) -> bool {
        self.warnings.log_lost()
    }

    /// What the user has to know and no answer says, each once: that the lock of a program that did not
    /// close a project was taken over, or that the project is on a drive of an unknown kind.
    pub fn take_warnings(&self) -> Vec<String> {
        self.warnings.take()
    }
}

impl BusTransport for HostTransport {
    fn send(&mut self, request: &BusRequest) -> Result<(), SendError> {
        self.transport.send(request)
    }

    fn recv(&mut self) -> Option<BusEvent> {
        self.transport.recv()
    }
}

/// How long a command waits for another program that uses the settings of the same user.
const SETTINGS_WAIT: Duration = Duration::from_secs(10);

/// Opens the store of the user's settings at `root`, and makes it first if there is none.
fn open_settings(root: &Path) -> Result<OpenedProject, HostError> {
    let named =
        |detail: String| HostError::Internal(format!("the folder of your settings, {}: {detail}", root.display()));
    // An empty folder is none yet.
    let is_there = root.try_exists().map_err(|e| named(e.to_string()))?;
    if !is_there || std::fs::read_dir(root).is_ok_and(|mut entries| entries.next().is_none()) {
        Store::create_own(root).map_err(|e| named(e.to_string()))?;
    }
    let end = Instant::now() + SETTINGS_WAIT;
    loop {
        let (code, detail, advice) = match OpenedProject::open(root, OpenMode::Write) {
            Err(HostError::Store { code, .. }) if code == "locked" && Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            Err(HostError::Store { code, detail, advice, .. }) => (code, detail, advice),
            done => return done,
        };
        return Err(named(match code.as_str() {
            "locked" => format!("another fid is using it ({detail}); wait until it has finished and try again"),
            // Versions before this one made it in place, and an interruption left it so.
            "part_missing" | "not_a_project" if is_unfinished(root) => format!(
                "an earlier fid was interrupted while it made the folder. It holds no settings yet: delete it, and \
                 the next command makes it again ({detail})"
            ),
            "schema_invalid" | "part_missing" | "not_a_project" | "schema_too_new" => format!(
                "{detail}. Put an earlier copy of the folder in its place; or rename the folder, and the next \
                 command makes an empty one"
            ),
            _ => format!("{detail}. {}", advice.unwrap_or_default()),
        }));
    }
}

/// Whether the folder is what an interrupted creation leaves: no database or an empty one, no stored content
/// and nothing that this program does not make. False if that cannot be told.
fn is_unfinished(root: &Path) -> bool {
    let gone = |e: std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    let no_database = std::fs::symlink_metadata(root.join(DB_FILE)).map_or_else(gone, |m| m.is_file() && m.len() == 0);
    let no_objects = std::fs::read_dir(root.join(BLOBS_DIR).join(SHA256_DIR))
        .map_or_else(gone, |mut entries| entries.next().is_none());
    let own = |name: &std::ffi::OsStr| CREATED_ENTRIES.iter().any(|own| name == *own);
    let only_own =
        std::fs::read_dir(root).is_ok_and(|mut entries| entries.all(|e| e.is_ok_and(|e| own(&e.file_name()))));
    no_database && no_objects && only_own
}
