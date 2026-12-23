//! The modes of `fid mcp` (spec node `AUTO.MCP.MODES`): what every mode shares.
//!
//! - [`Options`]: the command line of `fid mcp`;
//! - [`EmbeddedSurface`]: the tool catalog and the profiles of the manifest built into the
//!   program. Every mode computes its tool list from this alone, never from the project or the
//!   app it reaches, so the lists of all modes are equal byte for byte
//!   (REQ-AUTO.MCP.MODES-002, -004);
//! - [`ModeTransport`]: the transport of every mode. It answers the two lookups about the server
//!   itself, refuses writes to a project that is open read-only, and passes on the rest;
//! - [`run_session`]: the session over standard input and output, ended by the end of the input or
//!   by a [`StopHandle`].
//!
//! The modes themselves: [`headless`] (a session in this process), [`bridge`] (a running app)
//! and [`select`] (which of the two).
//!
//! No mode ever writes anything but MCP messages to the client's stream, and every failure to
//! start is reported before the first of them.

pub mod bridge;
pub mod headless;
pub mod select;
pub mod stop;
pub mod worker;

pub use stop::{stoppable, StopHandle, StoppableInput};

use crate::disclosure::manifest_command_values;
use crate::profiles::{
    parse_profile_bytes, resolve_profiles, ProfileIndex, ResolvedProfile, EXIT_USAGE, SHIPPED_PROFILES,
};
use crate::session::{
    manifest_major, validate_agent_name, AgentPrincipal, BranchRef, CatalogEntry, McpTransport, Session,
    SessionCatalog, SessionConfig, DEFAULT_AGENT_NAME, DEFAULT_CALL_TIMEOUT,
};
use crate::skills::{self, Skill};
use crate::watch::ClientWatch;
use fid_canon::CValue;
use fid_surface::jobs::SystemKeySource;
use fid_surface::jobs::{BusEvent, BusRequest, BusTransport, InstantClock, KeySource, Purpose, SendError};
use fid_surface::roots::is_handle;
use fid_surface::{project, Envelope, ErrorCode};
use fid_types::{CommandId, PrincipalKind, SideEffect};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::io::{Read, Write};
use std::sync::Arc;
use std::time::Duration;

/// Exit status of a failure to start that is neither a usage error nor a refusal by policy.
pub const EXIT_FAILED: u8 = 4;
/// Exit status of a refusal by policy (a raw path, a root that is not approved).
pub const EXIT_POLICY: u8 = 3;
/// Exit status when nothing ran because the app could not be reached.
pub const EXIT_NOT_RUN: u8 = 6;
/// How often the session looks for progress of running jobs while the client is silent.
const POLL_INTERVAL: Duration = Duration::from_millis(5);
/// Longest text of another program or of a lock record that a message repeats, in characters.
const SHOWN_CHARS: usize = 200;

const LIST_DOMAINS: &str = "tools.list_domains@1";
const GET_WORKFLOW: &str = "tools.get_workflow@1";

/// The two lookups about the server itself that no registry crate declares. They are answered by
/// [`ModeTransport`] and never reach a bus.
const SERVER_COMMANDS: &str = r#"[{"algorithms":[],"description":"Fetch a named metrology workflow guide. Without a name, list the guides there are.","determinism":"D0","effects":[],"exposure":["cli","mcp","python"],"fs_effect":"none","human_only":false,"id":"tools.get_workflow","idempotency":"natural","lifecycle":{"state":"active"},"major":1,"mcp_projection":"exposed","params_schema":{"additionalProperties":false,"properties":{"name":{"description":"The ID of a guide, as this tool lists them without a name.","maxLength":128,"type":"string"}},"type":"object"},"preconditions":[],"result_schema":{"type":"object"},"side_effect":"R0","title":"Get workflow","undo":"not_undoable","web":"available"},{"algorithms":[],"description":"List command domains served by this profile.","determinism":"D0","effects":[],"exposure":["cli","mcp","python"],"fs_effect":"none","human_only":false,"id":"tools.list_domains","idempotency":"natural","lifecycle":{"state":"active"},"major":1,"mcp_projection":"exposed","params_schema":{"additionalProperties":false,"properties":{},"type":"object"},"preconditions":[],"result_schema":{"type":"object"},"side_effect":"R0","title":"List domains","undo":"not_undoable","web":"available"}]"#;

// ------------------------------------------------------------------ failures to start

/// Why `fid mcp` did not start, or how its session ended early. Reported on standard error only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeFailure {
    /// The stable code, for example `raw_path_refused` or `app_unreachable`.
    pub code: String,
    /// The exit status of the process.
    pub exit: u8,
    pub detail: String,
}

impl ModeFailure {
    pub fn new(code: &str, exit: u8, detail: &str) -> ModeFailure {
        ModeFailure { code: code.to_string(), exit, detail: shown(detail) }
    }

    pub(crate) fn usage(code: &str, detail: &str) -> ModeFailure {
        ModeFailure::new(code, EXIT_USAGE, detail)
    }
}

impl fmt::Display for ModeFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.detail)
    }
}

impl std::error::Error for ModeFailure {}

/// `text` on one line, with control characters escaped, cut to a bounded length.
pub(crate) fn shown(text: &str) -> String {
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        if i >= SHOWN_CHARS.saturating_mul(4) {
            out.push_str("...");
            break;
        }
        if c.is_control() || crate::text::first_forbidden(c.encode_utf8(&mut [0; 4])).is_some() {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    out
}

// ------------------------------------------------------------------ the command line

/// The command line of `fid mcp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub bridge: bool,
    pub headless: bool,
    /// The project of a headless session: a `root:` handle.
    pub project: Option<String>,
    /// The server profile (`--server`).
    pub server: Option<String>,
    /// The name the person who configures the client gives the agent. It names the agent's branch.
    pub agent_name: String,
    /// List only the front door to clients of MCP 2026-07-28 (`--tools front-door`).
    pub front_door: bool,
    /// Not from the command line: how the session learns that its client is gone.
    pub watch: ClientWatch,
}

impl Options {
    /// Reads the arguments after `fid mcp`. An unknown option, a missing value, an option given
    /// twice or a bad agent name is a usage error; both modes at once is `mode_conflict`
    /// (REQ-AUTO.MCP.MODES.SELECT-002); a project that is not a handle is refused as
    /// [`check_project`] says.
    pub fn parse(args: &[String]) -> Result<Options, ModeFailure> {
        let usage = |detail: String| ModeFailure::usage("usage_error", &detail);
        let mut o = Options {
            bridge: false,
            headless: false,
            project: None,
            server: None,
            agent_name: DEFAULT_AGENT_NAME.to_string(),
            front_door: false,
            watch: ClientWatch::default(),
        };
        let (mut agent, mut tools) = (None, None);
        let mut rest = args.iter();
        while let Some(arg) = rest.next() {
            match arg.as_str() {
                "--bridge" => o.bridge = true,
                "--headless" => o.headless = true,
                _ => {
                    let (name, joined) = match arg.split_once('=') {
                        Some((name, value)) => (name, Some(value.to_string())),
                        None => (arg.as_str(), None),
                    };
                    let slot = match name {
                        "--project" => &mut o.project,
                        "--server" => &mut o.server,
                        "--agent-name" => &mut agent,
                        "--tools" => &mut tools,
                        _ => return Err(usage(format!("unknown mcp option `{name}`; `fid mcp --help` lists them"))),
                    };
                    let value = joined.or_else(|| rest.next().cloned()).filter(|v| !v.is_empty());
                    let Some(value) = value else { return Err(usage(format!("{name} needs a value"))) };
                    if slot.replace(value).is_some() {
                        return Err(usage(format!("{name} is given twice")));
                    }
                }
            }
        }
        o.front_door = match tools.as_deref() {
            None | Some("all") => false,
            Some("front-door") => true,
            Some(_) => return Err(usage("--tools is `all` or `front-door`".into())),
        };
        if let Some(name) = agent {
            o.agent_name = name;
        }
        validate_agent_name(&o.agent_name).map_err(|e| ModeFailure::usage(e.code(), &e.to_string()))?;
        if o.bridge && o.headless {
            return Err(ModeFailure::usage("mode_conflict", "--bridge and --headless exclude each other"));
        }
        if let Some(project) = &o.project {
            check_project(project)?;
            if o.bridge {
                return Err(usage("--project is for a headless session; a bridge uses the project of the app".into()));
            }
        }
        Ok(o)
    }
}

/// Refuses what is not a `root:` handle (REQ-AUTO.MCP.MODES.HEADLESS-003): an agent's session never
/// takes a raw path, whoever typed it. The path itself is not repeated.
pub fn check_project(project: &str) -> Result<(), ModeFailure> {
    if is_handle(project) {
        return Ok(());
    }
    if project.starts_with("root:") {
        return Err(ModeFailure::usage("bad_handle", "--project is not a well formed root:<root id>/<path> handle"));
    }
    Err(ModeFailure::new(
        "raw_path_refused",
        EXIT_POLICY,
        "--project takes a root:<root id>/<path> handle below an approved root, never a path \
         (docs/cli/connect-an-agent.md)",
    ))
}

// ------------------------------------------------------------------ the embedded surface

/// The tools and profiles of the manifest that is built into the program.
#[derive(Debug, Clone)]
pub struct EmbeddedSurface {
    catalog: SessionCatalog,
    index: ProfileIndex,
    manifest_digest: String,
    /// The Skills of the task guides, by guide ID, each with its title and the profile it is for.
    guides: Arc<BTreeMap<String, Skill>>,
    /// The commands that write, but never to the project of the session.
    outside_project: BTreeSet<CommandId>,
}

impl EmbeddedSurface {
    /// The surface of the manifest `bytes`, with the shipped profiles.
    pub fn new(bytes: &[u8]) -> Result<EmbeddedSurface, ModeFailure> {
        EmbeddedSurface::with_profiles(bytes, &SHIPPED_PROFILES)
    }

    /// The surface of the manifest `bytes`, with `profiles` as (name, contents). The commands about
    /// the server itself are added to a manifest that does not declare them.
    pub fn with_profiles(bytes: &[u8], profiles: &[(&str, &str)]) -> Result<EmbeddedSurface, ModeFailure> {
        let internal = |what: &str, e: &dyn fmt::Display| {
            ModeFailure::new("embedded_manifest", 1, &format!("the embedded {what} could not be read: {e}"))
        };
        let manifest_digest = fid_canon::digest_bytes(bytes).to_string();
        let mut manifest = fid_canon::parse(bytes).map_err(|e| internal("manifest", &e))?;
        let mut added = manifest_command_values();
        match fid_canon::parse(SERVER_COMMANDS.as_bytes()) {
            Ok(CValue::Arr(more)) => {
                for mut command in more {
                    let digest = fid_canon::digest(&command).map_err(|e| internal("server commands", &e))?;
                    if let CValue::Obj(o) = &mut command {
                        o.insert("definition_digest".to_string(), CValue::Str(digest.to_string()));
                    }
                    added.push(command);
                }
            }
            Ok(_) => return Err(internal("server commands", &"not a list")),
            Err(e) => return Err(internal("server commands", &e)),
        }
        if let CValue::Obj(m) = &mut manifest {
            if let Some(CValue::Arr(commands)) = m.get_mut("commands") {
                for command in added {
                    if !commands.iter().any(|c| command_key(c) == command_key(&command)) {
                        commands.push(command);
                    }
                }
                commands.sort_by(|a, b| command_key(a).cmp(&command_key(b)));
            }
        }
        let bytes = fid_canon::to_canonical_bytes(&manifest).map_err(|e| internal("manifest", &e))?;
        let projection = project(&bytes).map_err(|e| internal("manifest", &e))?;
        let catalog =
            SessionCatalog::from_projection_and_manifest(&projection, &manifest).map_err(|e| internal("tools", &e))?;
        let specs = profiles
            .iter()
            .map(|(name, text)| parse_profile_bytes(name, text.as_bytes()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| internal("profiles", &e))?;
        let index = resolve_profiles(&projection, &specs).map_err(|e| internal("profiles", &e))?;
        let guides = skills::emit(&projection, &specs).map_err(|e| internal("task guides", &e))?;
        let guides = Arc::new(guides.into_iter().map(|s| (s.guide.clone(), s)).collect());
        Ok(EmbeddedSurface { catalog, index, manifest_digest, guides, outside_project: BTreeSet::new() })
    }

    /// `sha256:` digest of the manifest this surface was made from.
    pub fn manifest_digest(&self) -> &str {
        &self.manifest_digest
    }

    pub fn catalog(&self) -> &SessionCatalog {
        &self.catalog
    }

    pub fn profiles(&self) -> &ProfileIndex {
        &self.index
    }

    /// The profile `server`, or the default one (REQ-AUTO.MCP.SRV-007, -008).
    pub fn profile(&self, server: Option<&str>) -> Result<ResolvedProfile, ModeFailure> {
        self.index.select(server).cloned().map_err(|e| ModeFailure::usage(e.code(), &e.to_string()))
    }

    /// Leaves `commands` out of every profile. For commands that this program knows and cannot carry out: an
    /// agent is not offered them, and a call by name is one of an unknown tool.
    pub fn leave_out(&mut self, commands: &BTreeSet<CommandId>) {
        for profile in &mut self.index.profiles {
            profile.served.retain(|c| !commands.contains(c));
            profile.front_door.retain(|c| !commands.contains(c));
        }
    }

    /// Names the commands that write, but never to the project of the session: they change the settings of the
    /// user. A session that may only read its project still has them.
    pub fn write_elsewhere(&mut self, commands: BTreeSet<CommandId>) {
        self.outside_project = commands;
    }

    /// Marks `command` as one that runs as a job. False if there is no such tool.
    pub fn mark_long_running(&mut self, command: &CommandId) -> bool {
        self.catalog.mark_long_running(command)
    }
}

fn command_key(command: &CValue) -> (&str, u32) {
    let CValue::Obj(o) = command else { return ("", 0) };
    let id = match o.get("id") {
        Some(CValue::Str(id)) => id.as_str(),
        _ => "",
    };
    (id, o.get("major").and_then(manifest_major).unwrap_or(0))
}

// ------------------------------------------------------------------ the transport of a mode

/// What a session may do to the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access {
    /// What the bus decides: the session holds the write lock, or has no project of its own.
    Bus,
    /// The project is open read-only, for the reason given, which names the holder of the write
    /// lock if another process has it.
    ReadOnly { reason: String },
}

/// The transport of every mode over the transport `T` that reaches a bus.
pub struct ModeTransport<T> {
    inner: T,
    access: Access,
    /// What every tool does to the project of the session, by command.
    classes: BTreeMap<CommandId, SideEffect>,
    /// The domains the profile serves, with the number of its tools in each.
    domains: BTreeMap<String, u64>,
    guides: Arc<BTreeMap<String, Skill>>,
    profile: String,
    queue: VecDeque<BusEvent>,
    keys: SystemKeySource,
    call_timeout: Duration,
}

impl<T> fmt::Debug for ModeTransport<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModeTransport").field("access", &self.access).finish_non_exhaustive()
    }
}

impl<T> ModeTransport<T> {
    pub fn new(inner: T, access: Access, surface: &EmbeddedSurface, profile: &ResolvedProfile) -> ModeTransport<T> {
        let entries = surface.catalog.entries_by_command();
        let class = |e: &&CatalogEntry| match surface.outside_project.contains(&e.tool.command) {
            // To the project it is as good as a read.
            true => SideEffect::R0,
            false => e.projection.side_effect,
        };
        let classes = entries.iter().map(|e| (e.tool.command.clone(), class(&e))).collect();
        let mut domains = BTreeMap::new();
        for command in &profile.served {
            *domains.entry(crate::profiles::domain_of(command).to_string()).or_insert(0) += 1;
        }
        ModeTransport {
            inner,
            access,
            classes,
            domains,
            guides: Arc::clone(&surface.guides),
            profile: profile.name.clone(),
            queue: VecDeque::new(),
            keys: SystemKeySource::new(),
            call_timeout: DEFAULT_CALL_TIMEOUT,
        }
    }

    /// How long a call may take before it is answered with what is certain.
    pub fn with_call_timeout(mut self, timeout: Duration) -> Self {
        self.call_timeout = timeout;
        self
    }

    /// The transport below this one.
    pub fn inner(&self) -> &T {
        &self.inner
    }

    /// The workflow guides of this profile: all by name and title, or the text of the one named.
    fn workflow(&self, id: &str, params: &CValue) -> Envelope {
        let object = |pairs: &[(&str, &str)]| {
            CValue::Obj(pairs.iter().map(|(k, v)| ((*k).to_string(), CValue::Str((*v).to_string()))).collect())
        };
        let mut guides = self.guides.values().filter(|g| g.profile == self.profile);
        match params {
            CValue::Obj(o) if o.keys().any(|k| k != "name") => {
                Envelope::failed(id, ErrorCode::ValidationError, "the only parameter is name", None)
            }
            CValue::Obj(o) => match o.get("name") {
                None => {
                    let rows = guides.map(|g| object(&[("name", &g.guide), ("title", &g.title)])).collect();
                    let rows = BTreeMap::from([("workflows".to_string(), CValue::Arr(rows))]);
                    Envelope::computed(id, CValue::Obj(rows))
                }
                Some(CValue::Str(name)) => match guides.find(|g| g.guide == *name) {
                    Some(g) => {
                        Envelope::computed(id, object(&[("name", &g.guide), ("title", &g.title), ("text", &g.text)]))
                    }
                    None => Envelope::failed(id, ErrorCode::NotFound, "there is no workflow guide of that name", None),
                },
                Some(_) => Envelope::failed(id, ErrorCode::ValidationError, "name must be a string", None),
            },
            _ => Envelope::failed(id, ErrorCode::ValidationError, "the parameters must be an object", None),
        }
    }

    /// What this transport answers itself: a lookup about the server, or the refusal of a write to
    /// a project that is open read-only (REQ-AUTO.MCP.MODES.HEADLESS-005). A command of a class
    /// that is not known here is refused like a write.
    fn answer(&self, request: &BusRequest) -> Option<Envelope> {
        let id = request.command.as_str();
        match id {
            LIST_DOMAINS => {
                let row = |(domain, tools): (&String, &u64)| {
                    CValue::Obj(BTreeMap::from([
                        ("domain".to_string(), CValue::Str(domain.clone())),
                        ("tools".to_string(), CValue::Num(*tools as f64)),
                    ]))
                };
                let rows = self.domains.iter().map(row).collect();
                return Some(Envelope::computed(
                    id,
                    CValue::Obj(BTreeMap::from([("domains".to_string(), CValue::Arr(rows))])),
                ));
            }
            GET_WORKFLOW => {
                return Some(self.workflow(id, &request.params));
            }
            _ => {}
        }
        let Access::ReadOnly { reason } = &self.access else { return None };
        let writes = match self.classes.get(&request.command) {
            Some(SideEffect::W1 | SideEffect::W2 | SideEffect::W3) | None => true,
            Some(_) => false,
        };
        writes.then(|| {
            let details = [("bus_code", "conflict"), ("bus_reason", "project_locked"), ("bus_origin", "bus")];
            let details = details.map(|(k, v)| (k.to_string(), CValue::Str(v.to_string())));
            Envelope::failed(
                id,
                ErrorCode::Conflict,
                &format!("the project is open read-only: {reason}; nothing was run"),
                Some(CValue::Obj(BTreeMap::from(details))),
            )
        })
    }
}

impl<T: BusTransport> BusTransport for ModeTransport<T> {
    fn send(&mut self, request: &BusRequest) -> Result<(), SendError> {
        if request.purpose == Purpose::Submit {
            if let Some(envelope) = self.answer(request) {
                let job = self.keys.next_key();
                self.queue.push_back(BusEvent::Accepted { key: request.key, job });
                self.queue.push_back(BusEvent::Finished { key: request.key, job, envelope: Box::new(envelope) });
                return Ok(());
            }
        }
        self.inner.send(request)
    }

    fn recv(&mut self) -> Option<BusEvent> {
        self.queue.pop_front().or_else(|| self.inner.recv())
    }
}

impl<T: McpTransport> McpTransport for ModeTransport<T> {
    fn bind_session(&mut self, channel: &'static str, principal: &AgentPrincipal, branch: &BranchRef) {
        self.inner.bind_session(channel, principal, branch);
    }

    fn principal_kind(&self) -> PrincipalKind {
        self.inner.principal_kind()
    }

    fn is_disconnected(&self) -> bool {
        self.queue.is_empty() && self.inner.is_disconnected()
    }

    fn watched(&self) -> bool {
        self.inner.watched()
    }

    fn idle(&mut self) {
        self.inner.idle();
    }

    fn set_waker(&mut self, wake: Box<dyn Fn() + Send>) {
        self.inner.set_waker(wake);
    }

    fn accepts_early(&self) -> bool {
        self.inner.accepts_early()
    }

    fn is_job(&self, key: crate::session::Uuid) -> bool {
        self.inner.is_job(key)
    }

    fn withdraw(&mut self, key: crate::session::Uuid) -> bool {
        self.inner.withdraw(key)
    }

    fn running_call(&self) -> Option<std::sync::Arc<dyn worker::RunningCall>> {
        self.inner.running_call()
    }

    fn failure(&self) -> Option<String> {
        self.inner.failure()
    }
}

// ------------------------------------------------------------------ the session

/// Serves one session until `input` ends, the bus is gone or a [`StopHandle`] stops it, then
/// cancels its running jobs and drops the transport, which releases what it holds. `mode` and
/// `reason` are reported to the client when it connects (REQ-AUTO.MCP.MODES.SELECT-007). Without a
/// `branch_index` the branch of the agent is not known here, and the client is not told one.
pub fn run_session<T, R, W>(
    surface: &EmbeddedSurface,
    options: &Options,
    transport: ModeTransport<T>,
    branch_index: Option<u64>,
    (mode, reason, notice): (&str, &str, Option<&str>),
    input: R,
    output: &mut W,
) -> Result<(), ModeFailure>
where
    T: McpTransport,
    R: Read + Send + 'static,
    W: Write,
{
    let text = |s: &str| CValue::Str(s.to_string());
    let config = SessionConfig {
        agent_name: options.agent_name.clone(),
        branch_index: branch_index.unwrap_or(1),
        tell_branch: branch_index.is_some(),
        list_front_door: options.front_door,
        call_timeout: transport.call_timeout,
        watch: options.watch.clone(),
        notice: notice.map(str::to_string),
        init_meta: BTreeMap::from([
            ("manifestDigest".to_string(), text(surface.manifest_digest())),
            ("mode".to_string(), text(mode)),
            ("reason".to_string(), text(reason)),
        ]),
        ..SessionConfig::default()
    };
    let profile = surface.profile(options.server.as_deref())?;
    let mut session =
        Session::new(profile, surface.catalog.clone(), transport, InstantClock::new(), SystemKeySource::new(), config)
            .map_err(|e| ModeFailure::new(e.code(), EXIT_FAILED, &e.to_string()))?;
    session
        .serve_stdio_live(input, output, POLL_INTERVAL)
        .map_err(|e| ModeFailure::new(e.code(), EXIT_FAILED, &e.to_string()))
}
