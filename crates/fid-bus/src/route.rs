//! Branch routing, per-branch writer locks and idempotency. Spec node `CORE.BUS.ROUTE`.
//!
//! - [`SessionRouter`]: the [`Router`] of the pipeline's route stage.
//!   - A non-agent principal (`human`, `script`, `service`, `device`, `system`) commits to the
//!     branch its session has open (REQ-003): the project's working branch until the session
//!     opens another ([`SessionRouter::open_branch`]).
//!   - An `agent` principal commits to its session's own branch `agent/<client>/<n>`
//!     (REQ-001). `<client>` is the agent name the MCP session layer bound to the session
//!     ([`SessionRouter::bind_agent`], `AUTO.MCP.SESS` REQ-001), reduced by [`client_of`];
//!     `<n>` is the next unused positive integer of that client ([`next_agent_number`]). The
//!     branch is created by the session's first commit, from the head of the branch the
//!     session has open: the route stage adds the `BranchCreated` event to that commit and
//!     the entry records it as `bus_route` (`CORE.JRN.ENTRY` REQ-013), the only origin the
//!     branch fold accepts for an `agent/` name.
//!   - An agent commits to a non-agent branch only while a human's opt-in for that branch
//!     and that agent session is recorded (`journal.set_branch_coediting@1`, owned by
//!     `CORE.JRN.BR.NAME`); such an entry carries `agent_coedited` (REQ-002).
//!   - Without a bound agent session or without a [`BranchTable`], an agent's commit-class
//!     call is `policy/agent_write_forbidden` (fail closed).
//! - [`BranchTable`]: the bus's own fold of the branch events (`BranchCreated`,
//!   `BranchProtected`, `CoeditingSet`), a [`CommitHook`] whose precommit is
//!   `Branches::apply` with the origin the entry header records. The router reads it to
//!   choose; the bus reads it again, under the branch's writer ticket, to check what the
//!   router chose (an agent on a non-agent branch needs the recorded opt-in whatever the
//!   router says).
//! - [`check_expected_head`]: the `expected_head` guard (REQ-004). A mismatch is a
//!   [`HeadConflict`] that carries the branch's current head; as a [`BusError`] it is
//!   `conflict/expected_head_mismatch` whose detail names the current head.
//! - [`BranchLocks`]: one FIFO ticket lock per branch (REQ-005). The pipeline takes the
//!   branch's ticket at the start of its route stage, once the branch is chosen, and holds it
//!   through the guards, the handler, the effects check and the commit, so a branch has one
//!   writer at a time and waiting writers are served in the order they took their tickets.
//! - **Idempotency (REQ-006 to REQ-008).** [`args_digest`] is the arguments digest of a call
//!   and [`Reply`] the reply a keyed commit is answered with; the pipeline stores both in the
//!   entry's idempotency record, which the journal writes in the entry's own transaction
//!   (`fid_journal::Journal::append_keyed`), and looks the key up under the branch ticket
//!   before any head check.
//!
//! **Agent branch numbers.** `<n>` is read from the branch table (the highest existing number
//! of the client plus 1), so it derives from journal state. Two sessions of one client that
//! commit for the first time at once are given the same number; they queue on that branch's
//! ticket, the first creates the branch, and the second, finding it taken once it holds the
//! ticket, is routed again and gets the next number. A session is bound to its branch only
//! when the commit that creates it has landed ([`Router::agent_branch_created`]); a first
//! commit that fails leaves no branch and no binding.
//!
//! **Lock order.** A call of [`crate::pipeline::Bus::execute`] takes, in this order and only
//! in this order:
//!
//! 1. at most one branch ticket at a time ([`BranchLocks::acquire`]), at the route stage (a
//!    call routed again after losing an agent branch number drops its ticket first);
//! 2. the bus's commit lock, inside the commit stage only, released before the call returns;
//! 3. locks inside the hooks and the journal, under the commit lock.
//!
//! The internal mutexes of [`BranchLocks`], [`SessionRouter`] and [`BranchTable`] are leaf
//! locks: each is held for a few map operations and never while waiting for, or taking, any
//! other lock (the ticket wait releases its mutex). A ticket is only ever waited for by a
//! call that holds no other bus lock (the route stage runs before the commit stage, and no
//! ticket is taken under the commit lock), and the holder of a ticket never waits for a
//! second one. So no cycle of waits can form between tickets and the commit lock. The commit
//! lock stays bus-wide because the commit hooks are bus-wide: their staged states are
//! installed in commit order across all branches. A thread must not take a second ticket of
//! a branch whose ticket it holds (it would wait for itself); the pipeline holds one at a
//! time.
//!
//! Determinism D0: routing reads only the session's bindings, the branch table and the class.

use crate::error::{BusError, ConflictReason, Detail, InternalReason, NotFoundReason, PolicyReason, ValidationReason};
use crate::handler::Event;
use crate::pipeline::{is_read, CommitHook, CommitRecord, Router, StagedFold, Watch};
use crate::policy::projection::RequestId;
use crate::principal::{Channel, Principal, PrincipalKind, SessionKey};
use fid_canon::{CValue, Digest};
use fid_journal::branch::{
    BranchError, BranchEvent, BranchName, Branches, EntryOrigin, Owner, SessionId as AgentSessionId, AGENT_PREFIX,
    BRANCH_CREATED, BRANCH_PROTECTED, COEDITING_SET,
};
use fid_registry::CommandDef;
use fid_types::{CommandId, SideEffect};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

fn invariant(detail: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(detail))
}

fn agent_forbidden(detail: &str) -> BusError {
    BusError::Policy(PolicyReason::AgentWriteForbidden, Detail::new(detail))
}

/// The bus error of a branch error (the codes and reasons `fid_journal::branch` names).
pub(crate) fn branch_error(e: &BranchError) -> BusError {
    let d = Detail::new(&e.detail());
    match e {
        BranchError::BadName(_) => BusError::Validation(ValidationReason::BadBranchName, d),
        BranchError::Schema(_) => BusError::Validation(ValidationReason::Schema, d),
        BranchError::UnknownBranch(_) => BusError::NotFound(NotFoundReason::UnknownBranch, d),
        BranchError::UnknownHead(_) => BusError::NotFound(NotFoundReason::UnknownEntity, d),
        BranchError::ClassForbidden(_) => BusError::Policy(PolicyReason::ClassForbidden, d),
        BranchError::HumanOnly(_) => BusError::Policy(PolicyReason::HumanOnly, d),
        BranchError::Tampered(_) => BusError::Internal(InternalReason::InvariantViolated, d),
    }
}

// ------------------------------------------------------------------ agent sessions

/// Longest `<client>` segment of an agent branch, in bytes (REQ-001).
pub const MAX_CLIENT_BYTES: usize = 32;

/// The `<client>` segment of an agent name (REQ-001: the name lower-cased and reduced to
/// `[a-z0-9-]{1,32}`): ASCII letters lower-cased, ASCII letters and digits kept, every run of
/// other characters replaced by one `-`, leading and trailing `-` dropped, the result cut to
/// [`MAX_CLIENT_BYTES`] and a trailing `-` dropped again. `None` when nothing is left (a name
/// without an ASCII letter or digit cannot name a branch).
pub fn client_of(agent_name: &str) -> Option<String> {
    let mut out = String::new();
    let mut gap = false;
    for c in agent_name.chars() {
        if c.is_ascii_alphanumeric() {
            if gap && !out.is_empty() {
                out.push('-');
            }
            gap = false;
            out.push(c.to_ascii_lowercase());
        } else {
            gap = true;
        }
    }
    // ASCII only, so a byte cut is a character cut.
    out.truncate(MAX_CLIENT_BYTES);
    while out.ends_with('-') {
        out.pop();
    }
    (!out.is_empty()).then_some(out)
}

/// The next unused `<n>` of `client` in `table` (REQ-001): the highest `n` of the existing
/// branches named exactly `agent/<client>/<n>` (a positive decimal `u64` without a leading
/// zero) plus 1, so 1 when the client has none. `None` when the numbers are exhausted.
pub fn next_agent_number(table: &Branches, client: &str) -> Option<u64> {
    let prefix = format!("{AGENT_PREFIX}{client}/");
    let mut highest: u64 = 0;
    for b in table.list() {
        let Some(tail) = b.name.as_str().strip_prefix(&prefix) else { continue };
        if tail.starts_with('0') || tail.is_empty() || !tail.bytes().all(|c| c.is_ascii_digit()) {
            continue;
        }
        if let Ok(n) = tail.parse::<u64>() {
            highest = highest.max(n);
        }
    }
    highest.checked_add(1)
}

/// An agent session as the MCP session layer binds it at session start (`AUTO.MCP.SESS`
/// REQ-001: the configured agent name and a fresh session ID). Neither value comes from what
/// the client says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSession {
    client: String,
    session: AgentSessionId,
}

impl AgentSession {
    /// The session of the agent configured as `agent_name` with the session ID `session_id`
    /// (the ID a human names in `journal.set_branch_coediting@1`). `validation/bad_branch_name`
    /// if the name reduces to no `<client>` ([`client_of`]); `validation/schema` if the ID is
    /// not a journal session ID (`fid_journal::branch::SESSION_PATTERN`).
    pub fn new(agent_name: &str, session_id: &str) -> Result<AgentSession, BusError> {
        let client = client_of(agent_name).ok_or_else(|| {
            let shown: String = agent_name.chars().take(64).collect();
            BusError::Validation(
                ValidationReason::BadBranchName,
                Detail::new(&format!(
                    "agent name {shown:?} holds no ASCII letter or digit, so it names no agent/<client>/<n> branch"
                )),
            )
        })?;
        let session = AgentSessionId::parse(session_id).map_err(|e| branch_error(&e))?;
        Ok(AgentSession { client, session })
    }

    /// The `<client>` segment of this agent's branches.
    pub fn client(&self) -> &str {
        &self.client
    }

    /// The session ID a co-editing opt-in names.
    pub fn session_id(&self) -> &AgentSessionId {
        &self.session
    }
}

// ------------------------------------------------------------------ the branch table

/// The bus's fold of the branch events of every entry it commits: which branches exist and
/// which agent sessions a human allowed on which branch (`CORE.JRN.BR.NAME`'s
/// [`Branches`]). Register it once with [`crate::pipeline::Bus::attach_branches`], which also
/// makes it a commit hook, and hand the same table to [`SessionRouter::with_branches`].
///
/// The table starts from the state its creator gives it: for a new project
/// `Branches::genesis`, for an opened one the replay of the journal's branch events (the
/// composition root's job; the bus has no entry reader). It then folds what the bus commits.
/// Branch heads are not kept here: the route stage reads heads from the journal.
#[derive(Debug)]
pub struct BranchTable {
    state: Mutex<Branches>,
}

impl BranchTable {
    /// A table holding `initial`.
    pub fn new(initial: Branches) -> BranchTable {
        BranchTable { state: Mutex::new(initial) }
    }

    fn lock(&self) -> Result<MutexGuard<'_, Branches>, BusError> {
        self.state.lock().map_err(|_| invariant("the branch table's lock is poisoned"))
    }

    /// A copy of the table as of the last installed commit.
    pub fn branches(&self) -> Result<Branches, BusError> {
        Ok(self.lock()?.clone())
    }

    /// Whether `branch` is in the table.
    pub fn has(&self, branch: &BranchName) -> Result<bool, BusError> {
        Ok(self.lock()?.get(branch.as_str()).is_some())
    }

    /// Whether a human's opt-in for `branch` and the agent session `session` is recorded.
    pub fn coedits(&self, branch: &BranchName, session: &AgentSessionId) -> Result<bool, BusError> {
        Ok(self.lock()?.coediting(branch.as_str()).is_some_and(|s| s.contains(session)))
    }
}

struct StagedTable<'a> {
    table: &'a BranchTable,
    copy: Branches,
}

impl CommitHook for BranchTable {
    fn name(&self) -> &str {
        "branch_table"
    }

    fn watch(&self) -> Watch {
        Watch::Effects(BTreeSet::from([BRANCH_CREATED, BRANCH_PROTECTED, COEDITING_SET].map(str::to_string)))
    }

    fn stage(&self) -> Result<Box<dyn StagedFold + '_>, BusError> {
        Ok(Box::new(StagedTable { table: self, copy: self.branches()? }))
    }
}

impl StagedFold for StagedTable<'_> {
    /// Folds the entry's branch events in event order, each with the origin its header
    /// records for it, so an event its origin could not have produced refuses the commit.
    fn precommit(&mut self, record: &CommitRecord<'_>, events: &[Event]) -> Result<(), BusError> {
        for (i, e) in events.iter().enumerate() {
            let type_id = e.type_id().as_str();
            if ![BRANCH_CREATED, BRANCH_PROTECTED, COEDITING_SET].contains(&type_id) {
                continue;
            }
            let event = BranchEvent::from_parts(type_id, e.body()).map_err(|e| branch_error(&e))?;
            let origin = EntryOrigin::of_event(record.header(), i)
                .map_err(|e| invariant(&format!("origin of event {i} of entry {}: {e}", record.hash())))?;
            self.copy.apply(&origin, &event).map_err(|e| branch_error(&e))?;
        }
        Ok(())
    }

    fn install(self: Box<Self>) -> Result<(), BusError> {
        *self.table.lock()? = self.copy;
        Ok(())
    }
}

// ------------------------------------------------------------------ target

/// The agent branch a commit creates (REQ-001): `agent/<client>/<n>`, forked from the head of
/// `source`. The bus builds the name and the `BranchCreated` event from these parts through
/// `fid_journal::branch::plan_agent_branch`; a router never hands it a name to create.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentBranch {
    pub client: String,
    pub n: u64,
    /// The branch the agent session has open; the new branch starts at its head.
    pub source: BranchName,
}

impl AgentBranch {
    /// `agent/<client>/<n>`, if that is a branch name.
    pub fn name(&self) -> Result<BranchName, BusError> {
        BranchName::parse(&format!("{AGENT_PREFIX}{}/{}", self.client, self.n)).map_err(|e| branch_error(&e))
    }
}

/// Where a call commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteTarget {
    /// The branch.
    pub branch: BranchName,
    /// Whether an agent commits to a non-agent branch under a recorded human opt-in
    /// (REQ-002); the entry then carries `agent_coedited`.
    pub coedited: bool,
    /// The agent session the router chose for, when the principal is an agent with a bound
    /// session; the bus checks a co-edited target against the opt-in recorded for it.
    pub agent: Option<AgentSession>,
    /// Set when the commit creates `branch` (an agent session's first commit, REQ-001).
    pub create: Option<AgentBranch>,
}

impl RouteTarget {
    /// A target on an existing branch, with no agent routing.
    pub fn plain(branch: BranchName) -> RouteTarget {
        RouteTarget { branch, coedited: false, agent: None, create: None }
    }
}

/// One agent session of the router: what was bound, and its branch once created.
#[derive(Debug, Clone)]
struct AgentState {
    session: AgentSession,
    branch: Option<BranchName>,
}

/// The router's per-session state, by (session table, session number).
#[derive(Debug, Default)]
struct Sessions {
    /// Each session's open branch; absent means the working branch.
    open: BTreeMap<(u64, u64), BranchName>,
    /// The agent sessions bound by the MCP session layer.
    agents: BTreeMap<(u64, u64), AgentState>,
}

/// The session router: each session's open branch, defaulting to the project's working
/// branch, and each agent session's own branch. Sessions are named by their bus-issued key
/// (table and number), never by anything the client sends.
#[derive(Debug)]
pub struct SessionRouter {
    working: BranchName,
    sessions: Mutex<Sessions>,
    branches: Option<Arc<BranchTable>>,
}

fn session_id(session: &SessionKey) -> (u64, u64) {
    (session.table_id(), session.number())
}

impl SessionRouter {
    /// A router whose sessions all have `working` open until they open another branch. It
    /// has no branch table, so it routes no agent commit (`policy/agent_write_forbidden`);
    /// see [`SessionRouter::with_branches`].
    pub fn new(working: BranchName) -> SessionRouter {
        SessionRouter { working, sessions: Mutex::new(Sessions::default()), branches: None }
    }

    /// [`SessionRouter::new`] reading `branches` to route agents (REQ-001, REQ-002). Attach
    /// the same table to the bus ([`crate::pipeline::Bus::attach_branches`]).
    pub fn with_branches(working: BranchName, branches: Arc<BranchTable>) -> SessionRouter {
        SessionRouter { working, sessions: Mutex::new(Sessions::default()), branches: Some(branches) }
    }

    fn map(&self) -> Result<MutexGuard<'_, Sessions>, BusError> {
        self.sessions.lock().map_err(|_| invariant("the session router's lock is poisoned"))
    }

    /// The project's working branch.
    pub fn working(&self) -> &BranchName {
        &self.working
    }

    /// Records that `session` now has `branch` open; its later commits go there (an agent
    /// session's: only under an opt-in for it, else to the agent's own branch, which then
    /// starts from this branch's head).
    pub fn open_branch(&self, session: &SessionKey, branch: BranchName) -> Result<(), BusError> {
        let mut map = self.map()?;
        if branch == self.working {
            map.open.remove(&session_id(session));
        } else {
            map.open.insert(session_id(session), branch);
        }
        Ok(())
    }

    /// Binds `agent` to `session` (the MCP session layer calls this once, at session start).
    /// Binding a session again is `internal/invariant_violated` unless it is the same agent
    /// session.
    pub fn bind_agent(&self, session: &SessionKey, agent: AgentSession) -> Result<(), BusError> {
        let mut map = self.map()?;
        match map.agents.get(&session_id(session)) {
            Some(bound) if bound.session == agent => Ok(()),
            Some(_) => Err(invariant("this session is already bound to another agent session")),
            None => {
                map.agents.insert(session_id(session), AgentState { session: agent, branch: None });
                Ok(())
            }
        }
    }

    /// The agent session bound to `session`, if any.
    pub fn agent_of(&self, session: &SessionKey) -> Result<Option<AgentSession>, BusError> {
        Ok(self.map()?.agents.get(&session_id(session)).map(|a| a.session.clone()))
    }

    /// The agent branch `session` created, if it has committed.
    pub fn agent_branch_of(&self, session: &SessionKey) -> Result<Option<BranchName>, BusError> {
        Ok(self.map()?.agents.get(&session_id(session)).and_then(|a| a.branch.clone()))
    }

    /// Forgets what `session` had open and its agent binding (call when the session ends); a
    /// later call of the same key sees the working branch again and no agent session.
    pub fn close_session(&self, session: &SessionKey) -> Result<(), BusError> {
        let mut map = self.map()?;
        map.open.remove(&session_id(session));
        map.agents.remove(&session_id(session));
        Ok(())
    }

    /// The branch `session` has open.
    pub fn open_branch_of(&self, session: &SessionKey) -> Result<BranchName, BusError> {
        Ok(self.map()?.open.get(&session_id(session)).cloned().unwrap_or_else(|| self.working.clone()))
    }

    /// `route::target`: where a call of class `class` by `principal` in `session` commits
    /// (for a read: the branch its call record names).
    ///
    /// - A non-agent principal's call goes to the session's open branch (REQ-003).
    /// - An agent's read names its own branch once it has one, else the open branch.
    /// - An agent's commit-class call goes to the open branch, co-edited, while that is a
    ///   non-agent branch with a recorded opt-in for this agent session (REQ-002); otherwise
    ///   to the session's own branch, which its first commit creates from the open branch's
    ///   head (REQ-001). Without a bound agent session or a branch table it is
    ///   `policy/agent_write_forbidden`.
    pub fn target(
        &self,
        principal: &Principal,
        session: &SessionKey,
        class: SideEffect,
    ) -> Result<RouteTarget, BusError> {
        let open = self.open_branch_of(session)?;
        if principal.kind() != PrincipalKind::Agent {
            return Ok(RouteTarget::plain(open));
        }
        let state = self.map()?.agents.get(&session_id(session)).cloned();
        if is_read(class) {
            let branch = state.and_then(|s| s.branch).unwrap_or(open);
            return Ok(RouteTarget::plain(branch));
        }
        let Some(table) = &self.branches else {
            return Err(agent_forbidden(
                "this router has no branch table, so it cannot give an agent its agent/<client>/<n> branch",
            ));
        };
        let Some(state) = state else {
            return Err(agent_forbidden(
                "no agent session is bound to this channel; the MCP session layer binds the agent name at session \
                 start",
            ));
        };
        let agent = Some(state.session.clone());
        if open.owner() == Owner::Human && table.coedits(&open, state.session.session_id())? {
            return Ok(RouteTarget { branch: open, coedited: true, agent, create: None });
        }
        if let Some(branch) = state.branch {
            return Ok(RouteTarget { branch, coedited: false, agent, create: None });
        }
        let client = state.session.client().to_string();
        let n = next_agent_number(&table.branches()?, &client)
            .ok_or_else(|| invariant("the agent branch numbers of this client are exhausted"))?;
        let create = AgentBranch { client, n, source: open };
        Ok(RouteTarget { branch: create.name()?, coedited: false, agent, create: Some(create) })
    }
}

impl Router for SessionRouter {
    fn branch(&self, principal: &Principal, channel: &dyn Channel, def: &CommandDef) -> Result<String, BusError> {
        Ok(self.target(principal, channel.session(), def.side_effect)?.branch.as_str().to_string())
    }

    /// The branch a commit of the principal would go to: a pending request is an entry like
    /// any other, so an agent's is filed on its own branch (created by the filing if it is
    /// the session's first commit) or, under an opt-in, on the open branch.
    fn request_branch(&self, principal: &Principal, channel: &dyn Channel) -> Result<String, BusError> {
        Ok(self.request_route(principal, channel)?.branch.as_str().to_string())
    }

    fn route(&self, principal: &Principal, channel: &dyn Channel, def: &CommandDef) -> Result<RouteTarget, BusError> {
        self.target(principal, channel.session(), def.side_effect)
    }

    fn request_route(&self, principal: &Principal, channel: &dyn Channel) -> Result<RouteTarget, BusError> {
        self.target(principal, channel.session(), SideEffect::W2)
    }

    fn agent_branch_created(&self, channel: &dyn Channel, branch: &BranchName) {
        // A poisoned lock loses only the memo: the session's next commit is then routed to a
        // new branch, and every later call fails on the same lock.
        if let Ok(mut map) = self.sessions.lock() {
            if let Some(agent) = map.agents.get_mut(&session_id(channel.session())) {
                agent.branch = Some(branch.clone());
            }
        }
    }
}

// ------------------------------------------------------------------ idempotency

/// The arguments digest of a call (REQ-006, REQ-007): SHA-256 of the RFC 8785 bytes of
/// `{"approval_of", "command", "params"}`, where `command` is `name@major`, `params` the
/// parameter document as entered and `approval_of` the request ID of an approval call, else
/// null. The command and the approval are part of it, so a key reused for another command,
/// or to approve the request it filed, is a mismatch and never answered with the other
/// call's reply.
pub fn args_digest(command: &CommandId, params: &CValue, approval_of: Option<&RequestId>) -> Result<Digest, BusError> {
    let doc = CValue::Obj(BTreeMap::from([
        ("approval_of".to_string(), approval_of.map_or(CValue::Null, |id| CValue::Str(id.to_string()))),
        ("command".to_string(), CValue::Str(command.as_str().to_string())),
        ("params".to_string(), params.clone()),
    ]));
    fid_canon::digest(&doc)
        .map_err(|e| BusError::Validation(ValidationReason::Schema, Detail::new(&format!("arguments digest: {e}"))))
}

/// The reply of a keyed commit, as its idempotency record stores it: what a retry of the
/// same call is answered with, together with the entry hash the record's row names.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// The command ran: `{"events", "kind": "done", "result"}`.
    Done { result: Option<CValue>, events: Vec<Event> },
    /// A pending request was filed: `{"kind": "pending", "request_id"}`.
    Pending { request_id: RequestId },
}

impl Reply {
    /// The stored document.
    pub fn to_value(&self) -> CValue {
        let s = |v: &str| CValue::Str(v.to_string());
        match self {
            Reply::Done { result, events } => CValue::Obj(BTreeMap::from([
                ("events".to_string(), CValue::Arr(events.iter().map(Event::to_value).collect())),
                ("kind".to_string(), s("done")),
                ("result".to_string(), result.clone().unwrap_or(CValue::Null)),
            ])),
            Reply::Pending { request_id } => CValue::Obj(BTreeMap::from([
                ("kind".to_string(), s("pending")),
                ("request_id".to_string(), s(&request_id.to_string())),
            ])),
        }
    }

    /// Reads a stored document strictly (exactly the keys of its kind). A `null` result reads
    /// as no result: a handler's result is never JSON null.
    pub fn from_value(v: &CValue) -> Result<Reply, BusError> {
        let bad = |why: &str| invariant(&format!("stored idempotency reply: {why}"));
        let CValue::Obj(o) = v else { return Err(bad("not an object")) };
        let keys: Vec<&str> = o.keys().map(String::as_str).collect();
        match o.get("kind") {
            Some(CValue::Str(k)) if k == "done" && keys == ["events", "kind", "result"] => {
                let Some(CValue::Arr(events)) = o.get("events") else { return Err(bad("events is not an array")) };
                let events = events
                    .iter()
                    .map(|e| Event::from_value(e.clone()))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| bad(&format!("event: {e}")))?;
                let result = o.get("result").filter(|r| **r != CValue::Null).cloned();
                Ok(Reply::Done { result, events })
            }
            Some(CValue::Str(k)) if k == "pending" && keys == ["kind", "request_id"] => {
                let Some(CValue::Str(id)) = o.get("request_id") else { return Err(bad("request_id is not a string")) };
                let request_id = RequestId::parse(id).map_err(|e| bad(&format!("request_id: {e}")))?;
                Ok(Reply::Pending { request_id })
            }
            _ => Err(bad(&format!("unknown kind or keys {keys:?}"))),
        }
    }
}

// ------------------------------------------------------------------ expected_head

/// An `expected_head` that is not the branch head (REQ-004), with the current head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadConflict {
    pub branch: String,
    /// The head the caller expected.
    pub expected: Digest,
    /// The branch's current head (`GENESIS_PREV` for a branch with no entry).
    pub current: Digest,
}

impl fmt::Display for HeadConflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "branch {}: expected head {}, current head {}", self.branch, self.expected, self.current)
    }
}

impl From<HeadConflict> for BusError {
    /// `conflict/expected_head_mismatch`; the detail is the [`fmt::Display`] text, which names
    /// the current head.
    fn from(c: HeadConflict) -> BusError {
        BusError::Conflict(ConflictReason::ExpectedHeadMismatch, Detail::new(&c.to_string()))
    }
}

/// The `expected_head` guard: `Ok` when there is no expectation or it is the current head.
pub fn check_expected_head(branch: &str, expected: Option<Digest>, current: Digest) -> Result<(), HeadConflict> {
    match expected {
        Some(expected) if expected != current => Err(HeadConflict { branch: branch.to_string(), expected, current }),
        _ => Ok(()),
    }
}

// ------------------------------------------------------------------ branch locks

/// One branch's ticket counters: `next` is the next ticket to hand out, `serving` the ticket
/// that holds the branch. `next - serving` callers hold or wait for the branch.
#[derive(Debug, Default)]
struct Queue {
    next: u64,
    serving: u64,
}

#[derive(Debug, Default)]
struct LocksInner {
    queues: Mutex<BTreeMap<String, Queue>>,
    turn: Condvar,
}

impl LocksInner {
    /// The queue map. Poisoning is recovered from on purpose: the map holds only counters,
    /// every critical section leaves them consistent before anything that could panic, and
    /// refusing here would strand callers that already hold tickets (their release would be
    /// lost, and every later writer of the branch would wait forever).
    fn queues(&self) -> MutexGuard<'_, BTreeMap<String, Queue>> {
        self.queues.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Per-branch FIFO writer locks (REQ-005; module docs for the lock order). Cloning shares
/// the same locks.
#[derive(Debug, Clone, Default)]
pub struct BranchLocks {
    inner: Arc<LocksInner>,
}

/// The right to write one branch, held from the route stage through the commit. Dropping it
/// releases the branch to the next ticket in arrival order (also when the holder unwinds).
#[derive(Debug)]
pub struct BranchTicket {
    inner: Arc<LocksInner>,
    branch: String,
}

impl BranchTicket {
    /// The branch this ticket holds.
    pub fn branch(&self) -> &str {
        &self.branch
    }
}

impl BranchLocks {
    /// No branch held.
    pub fn new() -> BranchLocks {
        BranchLocks::default()
    }

    /// Takes the next ticket of `branch` and waits until it is served. Callers are served in
    /// the order they took their tickets. Must not be called while holding a ticket of the
    /// same branch, nor while holding the bus's commit lock (module docs).
    pub fn acquire(&self, branch: &BranchName) -> Result<BranchTicket, BusError> {
        let name = branch.as_str();
        let mut queues = self.inner.queues();
        let queue = queues.entry(name.to_string()).or_default();
        let ticket = queue.next;
        queue.next = ticket.checked_add(1).ok_or_else(|| invariant("branch ticket counter overflow"))?;
        // From here the ticket is taken: every exit must serve it, which the ticket's drop does.
        let held = BranchTicket { inner: Arc::clone(&self.inner), branch: name.to_string() };
        loop {
            let served = queues.get(name).map(|q| q.serving == ticket);
            match served {
                Some(true) => break,
                Some(false) => {}
                None => {
                    // Release the map before `held` is dropped: its drop locks the map.
                    drop(queues);
                    return Err(invariant("a branch queue vanished while a ticket was waiting"));
                }
            }
            queues = self.inner.turn.wait(queues).unwrap_or_else(PoisonError::into_inner);
        }
        drop(queues);
        Ok(held)
    }

    /// How many callers hold or wait for `branch` (0 when it is free).
    pub fn queued(&self, branch: &str) -> u64 {
        self.inner.queues().get(branch).map_or(0, |q| q.next.saturating_sub(q.serving))
    }
}

impl Drop for BranchTicket {
    fn drop(&mut self) {
        let mut queues = self.inner.queues();
        let empty = match queues.get_mut(&self.branch) {
            Some(q) => {
                q.serving = q.serving.saturating_add(1);
                q.serving >= q.next
            }
            None => false,
        };
        if empty {
            queues.remove(&self.branch);
        }
        drop(queues);
        self.inner.turn.notify_all();
    }
}
