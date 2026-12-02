//! Branch routing, co-editing opt-in, optimistic concurrency, per-branch writer locks and
//! idempotency helpers. Spec node `CORE.BUS.ROUTE`.
//!
//! - **Branch selection (REQ-001..003):** [`SessionRouter`] routes every non-agent principal
//!   (`human`, `script`, `service`, `device`, `system`) to the branch its session has open
//!   (defaulting to the project's working branch). An `agent` principal's commit-class call
//!   checks first for a recorded human co-editing opt-in on the session's open non-agent
//!   branch ([`BranchState`] / [`BranchHook`], setting [`RouteTarget::coedited`] = `true`);
//!   otherwise it routes to `agent/<client>/<n>`, where `<client>` is the authenticated client
//!   name (never [`crate::principal::SelfAsserted`]) reduced by [`reduce_client_name`] to
//!   `[a-z0-9-]{1,32}` and `<n>` is the next unused positive integer from
//!   [`next_agent_branch_number`], created lazily from the session's working head on first
//!   commit via [`fid_journal::branch::plan_agent_branch`] with [`EventSource::BusRoute`].
//! - **Optimistic concurrency (REQ-004):** [`check_expected_head`] returns [`HeadConflict`]
//!   carrying the branch's current head (`conflict/expected_head_mismatch`).
//! - **Per-branch serialisation (REQ-005):** [`BranchLocks`] provides one FIFO ticket lock per
//!   branch, acquired at the route stage and held through the idempotency check, head guards,
//!   handler, effects check and commit.
//! - **Idempotency (REQ-006..008):** [`validate_idempotency_key`], [`args_digest`] (RFC 8785
//!   SHA-256 over `{"command", "params"}`) and [`IdempotencyDecision`]; persisted atomically
//!   with the journal entry in `fid-journal` / `fid-store` schema v2.
//!
//! **Lock order.** A call of [`crate::pipeline::Bus::execute`] takes, in this order and only
//! in this order:
//!
//! 1. at most one branch ticket ([`BranchLocks::acquire`]), at the route stage;
//! 2. the bus's commit lock, inside the commit stage only, released before the call returns;
//! 3. locks inside the hooks and the journal, under the commit lock.
//!
//! The internal mutexes of [`BranchLocks`], [`SessionRouter`] and [`BranchHook`] are leaf
//! locks: each is held for map operations only and never while waiting for or taking another
//! lock.
//!
//! Determinism D0: client-name reduction, branch numbering, session ID encoding and argument
//! digests derive solely from authenticated inputs and durable journal state.

use crate::error::{BusError, ConflictReason, Detail, InternalReason, NotFoundReason, PolicyReason, ValidationReason};
use crate::handler::Event;
use crate::pipeline::{is_read, CommitHook, CommitRecord, RecordJournal, Router, StagedFold, Watch};
use crate::principal::{forbidden, Channel, Principal, PrincipalKind, SessionKey};
use fid_canon::{digest as canon_digest, CValue, Digest};
use fid_journal::branch::{
    BranchError, BranchEvent, BranchName, Branches, EntryOrigin as JournalOrigin, Owner, SessionId as JournalSessionId,
    AGENT_PREFIX, BRANCH_CREATED, BRANCH_PROTECTED, COEDITING_SET,
};
use fid_journal::{EntryHash, Journal, MAX_IDEMPOTENCY_KEY_BYTES as JOURNAL_MAX_IDEMPOTENCY_KEY_BYTES};
use fid_registry::CommandDef;
use fid_types::{CommandId, Digest as TypesDigest, SideEffect};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use unicode_normalization::is_nfc;

/// Maximum length in bytes of a reduced agent `<client>` branch segment (REQ-001).
pub const MAX_CLIENT_BYTES: usize = 32;

/// Maximum length in bytes of an idempotency key (REQ-006..008).
pub const MAX_IDEMPOTENCY_KEY_BYTES: usize = JOURNAL_MAX_IDEMPOTENCY_KEY_BYTES;

fn invariant(detail: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(detail))
}

/// Maps a [`BranchError`] to its published v3 bus error code and reason.
pub(crate) fn branch_error_to_bus(e: &BranchError) -> BusError {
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

// ------------------------------------------------------------------ D0 helpers

/// Reduces a configured agent name to `[a-z0-9-]{1,32}` (REQ-001, AC-1): ASCII lowercase,
/// keeping `[a-z0-9]`, collapsing any contiguous run of non-alphanumeric characters to a
/// single `'-'`, trimming leading and trailing `'-'`, and truncating to [`MAX_CLIENT_BYTES`]
/// without leaving a trailing `'-'`. Rejects inputs that reduce to empty with
/// `validation/bad_branch_name`.
pub fn reduce_client_name(raw: &str) -> Result<String, BusError> {
    let mut out = String::with_capacity(MAX_CLIENT_BYTES);
    let mut pending_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            if pending_dash && !out.is_empty() {
                if out.len() + 1 >= MAX_CLIENT_BYTES {
                    // No room for both '-' and this character (a trailing '-' would be trimmed).
                    break;
                }
                out.push('-');
            }
            if out.len() >= MAX_CLIENT_BYTES {
                break;
            }
            out.push(ch.to_ascii_lowercase());
            pending_dash = false;
        } else {
            pending_dash = true;
        }
    }
    if out.is_empty() {
        return Err(BusError::Validation(
            ValidationReason::BadBranchName,
            Detail::new("agent client name reduces to empty under [a-z0-9-]{1,32}"),
        ));
    }
    Ok(out)
}

fn is_valid_reduced_client(client: &str) -> bool {
    !client.is_empty()
        && client.len() <= MAX_CLIENT_BYTES
        && !client.starts_with('-')
        && !client.ends_with('-')
        && client.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Computes `<n>`, the next unused positive integer for `agent/<client>/<n>` (REQ-001, D0).
///
/// Inspects every name in `existing_branches` with prefix `agent/<client>/` whose suffix is a
/// canonical positive decimal integer (`[1-9][0-9]*`, ignoring `0`, leading zeros such as
/// `01`, non-numeric suffixes, and deeper paths) and returns `max(n) + 1` (or `1` if none).
/// Fails closed with `internal/invariant_violated` on `u64` overflow.
pub fn next_agent_branch_number<'a>(
    client: &str,
    existing_branches: impl IntoIterator<Item = &'a str>,
) -> Result<u64, BusError> {
    if !is_valid_reduced_client(client) {
        return Err(BusError::Validation(
            ValidationReason::BadBranchName,
            Detail::new("agent client segment does not match reduced [a-z0-9-]{1,32}"),
        ));
    }
    let prefix = format!("{AGENT_PREFIX}{client}/");
    let mut max_n: u64 = 0;
    for branch in existing_branches {
        let Some(suffix) = branch.strip_prefix(&prefix) else { continue };
        if suffix.is_empty() || suffix.starts_with('0') || !suffix.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let n = suffix.parse::<u64>().map_err(|_| invariant("agent branch number overflows u64"))?;
        if n > max_n {
            max_n = n;
        }
    }
    max_n.checked_add(1).ok_or_else(|| invariant("agent branch number overflows u64"))
}

/// Validates an idempotency key: 1..=[`MAX_IDEMPOTENCY_KEY_BYTES`] UTF-8 bytes in Unicode NFC
/// with no forbidden control, format, separator, private-use, default-ignorable, unassigned or
/// non-ASCII blank characters (`validation/schema` on failure).
pub fn validate_idempotency_key(key: &str) -> Result<(), BusError> {
    if key.is_empty() {
        return Err(BusError::Validation(ValidationReason::Schema, Detail::new("idempotency_key must not be empty")));
    }
    if key.len() > MAX_IDEMPOTENCY_KEY_BYTES {
        return Err(BusError::Validation(
            ValidationReason::Schema,
            Detail::new(&format!("idempotency_key has {} bytes, at most {MAX_IDEMPOTENCY_KEY_BYTES}", key.len())),
        ));
    }
    if let Some(err) = key.chars().find_map(forbidden) {
        return Err(BusError::Validation(
            ValidationReason::Schema,
            Detail::new(&format!("idempotency_key contains forbidden character ({err})")),
        ));
    }
    if !is_nfc(key) {
        return Err(BusError::Validation(
            ValidationReason::Schema,
            Detail::new("idempotency_key is not in Unicode Normalization Form C"),
        ));
    }
    Ok(())
}

/// Computes the canonical RFC 8785 SHA-256 digest of `{"command": command, "params": params}`
/// for idempotency comparison (REQ-006, REQ-007).
pub fn args_digest(command: &CommandId, params: &CValue) -> Result<Digest, BusError> {
    let mut o = BTreeMap::new();
    o.insert("command".to_string(), CValue::Str(command.as_str().to_string()));
    o.insert("params".to_string(), params.clone());
    canon_digest(&CValue::Obj(o)).map_err(|e| {
        BusError::Validation(ValidationReason::Schema, Detail::new(&format!("idempotency args_digest: {e}")))
    })
}

/// Encodes a bus-issued [`SessionKey`] as a [`fid_journal::branch::SessionId`] conforming to
/// `SESSION_PATTERN` (`^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$`, never using `#` from
/// [`SessionKey::journal_id`]).
///
/// The format `<label>:<number>` is injective over bus-issued session numbers within a
/// [`crate::principal::SessionTable`], so a new session that reuses a display label never
/// inherits an earlier session's co-editing opt-in.
pub fn branch_session_id(session: &SessionKey) -> Result<JournalSessionId, BusError> {
    let raw = format!("{}:{}", session.label().as_str(), session.number());
    JournalSessionId::parse(&raw).map_err(|e| branch_error_to_bus(&e))
}

/// Parses `agent/<client>/<n>` into `(client, n)`.
fn parse_agent_branch_parts(branch: &BranchName) -> Result<(String, u64), BusError> {
    let rest = branch
        .as_str()
        .strip_prefix(AGENT_PREFIX)
        .ok_or_else(|| invariant("assigned agent branch is outside agent/ namespace"))?;
    let (client, num_str) = rest.split_once('/').ok_or_else(|| invariant("assigned agent branch lacks /<n> suffix"))?;
    if !is_valid_reduced_client(client)
        || num_str.is_empty()
        || num_str.starts_with('0')
        || !num_str.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(invariant("assigned agent branch is not canonical agent/<client>/<n>"));
    }
    let n = num_str.parse::<u64>().map_err(|_| invariant("assigned agent branch number overflows u64"))?;
    Ok((client.to_string(), n))
}

// ------------------------------------------------------------------ branch state & hook

/// Read-only view of the authoritative journal branch table (including recorded human
/// co-editing opt-ins, REQ-002).
pub trait BranchState: Send + Sync {
    /// Returns a snapshot of the authoritative branch table.
    fn branches(&self) -> Result<Branches, BusError>;
}

/// Authoritative branch-table fold implementing both [`BranchState`] and [`CommitHook`]
/// (watching `BranchCreated`, `BranchProtected`, and `CoeditingSet`), so human
/// `journal.set_branch_coediting@1` and `EventSource::BusRoute` `BranchCreated` events fold
/// atomically with their commits.
#[derive(Debug)]
pub struct BranchHook {
    branches: Mutex<Branches>,
}

impl BranchHook {
    /// Creates a branch hook initialised with `branches`.
    pub fn new(branches: Branches) -> BranchHook {
        BranchHook { branches: Mutex::new(branches) }
    }

    /// Rebuilds a [`BranchHook`] from every committed entry in `journal` by verifying headers
    /// and folding all branch events in append order.
    pub fn from_journal(journal: &Journal) -> Result<BranchHook, BusError> {
        let branches = journal.replay_branches().map_err(|e| crate::pipeline::journal_error(&e))?;
        Ok(BranchHook::new(branches))
    }

    fn lock_branches(&self) -> Result<MutexGuard<'_, Branches>, BusError> {
        self.branches.lock().map_err(|_| invariant("the branch hook's lock is poisoned"))
    }
}

impl BranchState for BranchHook {
    fn branches(&self) -> Result<Branches, BusError> {
        Ok(self.lock_branches()?.clone())
    }
}

struct BranchStage<'a> {
    hook: &'a BranchHook,
    copy: Branches,
}

impl CommitHook for BranchHook {
    fn name(&self) -> &str {
        "branch_table"
    }

    fn watch(&self) -> Watch {
        Watch::Effects(BTreeSet::from([
            BRANCH_CREATED.to_string(),
            BRANCH_PROTECTED.to_string(),
            COEDITING_SET.to_string(),
        ]))
    }

    fn stage(&self) -> Result<Box<dyn StagedFold + '_>, BusError> {
        let copy = self.lock_branches()?.clone();
        Ok(Box::new(BranchStage { hook: self, copy }))
    }
}

impl StagedFold for BranchStage<'_> {
    fn precommit(&mut self, record: &CommitRecord<'_>, events: &[Event]) -> Result<(), BusError> {
        for (i, ev) in events.iter().enumerate() {
            let ty = ev.type_id().as_str();
            if !matches!(ty, BRANCH_CREATED | BRANCH_PROTECTED | COEDITING_SET) {
                continue;
            }
            let origin = JournalOrigin::of_event(record.header(), i)
                .map_err(|e| invariant(&format!("branch fold origin at event {i}: {e}")))?;
            let branch_ev = BranchEvent::from_parts(ty, ev.body()).map_err(|e| branch_error_to_bus(&e))?;
            self.copy.apply(&origin, &branch_ev).map_err(|e| branch_error_to_bus(&e))?;
            if let BranchEvent::Created { ref name, .. } = branch_ev {
                if name.as_str() == record.header().branch {
                    self.copy
                        .set_head(name, TypesDigest::from_bytes(record.hash().0))
                        .map_err(|e| branch_error_to_bus(&e))?;
                }
            }
        }
        Ok(())
    }

    fn install(self: Box<Self>) -> Result<(), BusError> {
        *self.hook.lock_branches()? = self.copy;
        Ok(())
    }
}

// ------------------------------------------------------------------ target & idempotency decision

/// Where a call commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteTarget {
    /// The target branch.
    pub branch: BranchName,
    /// True iff an agent commits to a non-agent branch under a recorded human co-editing
    /// opt-in (REQ-002).
    pub coedited: bool,
    /// `Some((client, n))` when this call will lazily create `agent/<client>/<n>` from the
    /// session's working head on its first commit (REQ-001).
    pub create_agent_branch: Option<(String, u64)>,
}

/// Outcome of the route stage's idempotency lookup (REQ-006..007).
#[derive(Debug, Clone, PartialEq)]
pub enum IdempotencyDecision {
    /// Key was not previously committed on this branch; proceed to execute and commit.
    Proceed,
    /// Key was previously committed on this branch with the same `args_digest`; return the
    /// original entry hash, result and events without committing again.
    Replay { entry: EntryHash, result: Option<CValue>, events: Vec<Event> },
}

/// The session router: each session's open branch (defaulting to the project's working branch),
/// lazily allocated agent branches `agent/<client>/<n>`, optional session-bound agent client
/// names, and optional authoritative [`BranchState`] for co-editing opt-in checks.
///
/// Sessions are keyed by their bus-issued [`SessionKey`] (table and number), never by client
/// self-asserted text.
pub struct SessionRouter {
    working: BranchName,
    open: Mutex<OpenBranches>,
    agent_branches: Mutex<BTreeMap<(u64, u64), BranchName>>,
    agent_clients: Mutex<BTreeMap<(u64, u64), String>>,
    branches: Option<Arc<dyn BranchState>>,
}

impl fmt::Debug for SessionRouter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionRouter")
            .field("working", &self.working)
            .field("has_branches", &self.branches.is_some())
            .finish_non_exhaustive()
    }
}

/// Each session's open branch, by (session table, session number); absent means the working
/// branch.
type OpenBranches = BTreeMap<(u64, u64), BranchName>;

/// Each agent session's allocated `agent/<client>/<n>` branch, by (session table, session number).
type AgentBranches = BTreeMap<(u64, u64), BranchName>;

/// Each agent session's authenticated client name binding, by (session table, session number).
type AgentClients = BTreeMap<(u64, u64), String>;

fn session_id(session: &SessionKey) -> (u64, u64) {
    (session.table_id(), session.number())
}

impl SessionRouter {
    /// A router whose sessions all have `working` open until they open another branch, with no
    /// branch state attached (co-editing opt-in cannot be observed without [`Self::with_branches`]).
    pub fn new(working: BranchName) -> SessionRouter {
        SessionRouter {
            working,
            open: Mutex::new(BTreeMap::new()),
            agent_branches: Mutex::new(BTreeMap::new()),
            agent_clients: Mutex::new(BTreeMap::new()),
            branches: None,
        }
    }

    /// A router attached to authoritative [`BranchState`] (typically a [`BranchHook`]
    /// registered on the same [`crate::pipeline::Bus`]) so human co-editing opt-ins and
    /// existing branches are observed deterministically.
    pub fn with_branches(working: BranchName, branches: Arc<dyn BranchState>) -> SessionRouter {
        SessionRouter {
            working,
            open: Mutex::new(BTreeMap::new()),
            agent_branches: Mutex::new(BTreeMap::new()),
            agent_clients: Mutex::new(BTreeMap::new()),
            branches: Some(branches),
        }
    }

    fn open_map(&self) -> Result<MutexGuard<'_, OpenBranches>, BusError> {
        self.open.lock().map_err(|_| invariant("the session router's open-branch lock is poisoned"))
    }

    fn agent_branch_map(&self) -> Result<MutexGuard<'_, AgentBranches>, BusError> {
        self.agent_branches.lock().map_err(|_| invariant("the session router's agent-branch lock is poisoned"))
    }

    fn agent_client_map(&self) -> Result<MutexGuard<'_, AgentClients>, BusError> {
        self.agent_clients.lock().map_err(|_| invariant("the session router's agent-client lock is poisoned"))
    }

    /// The project's working branch.
    pub fn working(&self) -> &BranchName {
        &self.working
    }

    /// Records that `session` now has `branch` open; its later commits go there.
    pub fn open_branch(&self, session: &SessionKey, branch: BranchName) -> Result<(), BusError> {
        let mut map = self.open_map()?;
        if branch == self.working {
            map.remove(&session_id(session));
        } else {
            map.insert(session_id(session), branch);
        }
        Ok(())
    }

    /// Binds an authenticated agent client name to `session` (fallback when the channel's
    /// [`Principal::client_id`] is unset; never populated from self-asserted client data).
    /// Fails closed with `validation/bad_branch_name` if `name` reduces to empty.
    pub fn set_agent_client(&self, session: &SessionKey, name: &str) -> Result<(), BusError> {
        let reduced = reduce_client_name(name)?;
        self.agent_client_map()?.insert(session_id(session), reduced);
        Ok(())
    }

    /// The `agent/<client>/<n>` branch currently allocated to `session`, if any.
    pub fn agent_branch_of(&self, session: &SessionKey) -> Result<Option<BranchName>, BusError> {
        Ok(self.agent_branch_map()?.get(&session_id(session)).cloned())
    }

    /// Forgets the open branch, any allocated agent branch, and any bound agent client name
    /// for `session` (call when the session ends).
    pub fn close_session(&self, session: &SessionKey) -> Result<(), BusError> {
        let key = session_id(session);
        self.open_map()?.remove(&key);
        self.agent_branch_map()?.remove(&key);
        self.agent_client_map()?.remove(&key);
        Ok(())
    }

    /// The branch `session` has open.
    pub fn open_branch_of(&self, session: &SessionKey) -> Result<BranchName, BusError> {
        Ok(self.open_map()?.get(&session_id(session)).cloned().unwrap_or_else(|| self.working.clone()))
    }

    /// `route::target` (REQ-001..003) without an external journal branch list; uses attached
    /// [`BranchState`] and in-flight allocations.
    pub fn target(
        &self,
        principal: &Principal,
        session: &SessionKey,
        class: SideEffect,
    ) -> Result<RouteTarget, BusError> {
        self.route_target(principal, session, class, &[])
    }

    /// Full routing decision against `existing_branches` from the durable journal plus any
    /// attached [`BranchState`] and in-flight session allocations (REQ-001..003).
    pub fn route_target(
        &self,
        principal: &Principal,
        session: &SessionKey,
        class: SideEffect,
        existing_branches: &[String],
    ) -> Result<RouteTarget, BusError> {
        let open = self.open_branch_of(session)?;
        if is_read(class) || principal.kind() != PrincipalKind::Agent {
            return Ok(RouteTarget { branch: open, coedited: false, create_agent_branch: None });
        }

        let branches_table = match &self.branches {
            Some(bs) => Some(bs.branches()?),
            None => None,
        };

        // 1. Check recorded human co-editing opt-in first (REQ-002, AC-2).
        if open.owner() != Owner::Agent {
            if let Some(ref table) = branches_table {
                if let Some(allowed) = table.coediting(open.as_str()) {
                    if let Ok(sid) = branch_session_id(session) {
                        if allowed.contains(&sid) {
                            return Ok(RouteTarget { branch: open, coedited: true, create_agent_branch: None });
                        }
                    }
                }
            }
        }

        // 2. Otherwise route to agent/<client>/<n> (REQ-001, AC-1).
        // Read the bound agent name strictly from authenticated channel data or session
        // binding — NEVER from `principal.self_asserted()` (C6 untrusted).
        let key = session_id(session);
        let bound_name = match principal.client_id() {
            Some(cid) => cid.as_str().to_string(),
            None => self.agent_client_map()?.get(&key).cloned().ok_or_else(|| {
                BusError::Policy(
                    PolicyReason::AgentWriteForbidden,
                    Detail::new("agent session has no authenticated client name bound for agent branch routing"),
                )
            })?,
        };
        let client = reduce_client_name(&bound_name)?;

        let mut durable: BTreeSet<String> = existing_branches.iter().cloned().collect();
        if let Some(ref table) = branches_table {
            for b in table.list() {
                durable.insert(b.name.as_str().to_string());
            }
        }

        let mut map = self.agent_branch_map()?;
        if let Some(assigned) = map.get(&key).cloned() {
            let create =
                if durable.contains(assigned.as_str()) { None } else { Some(parse_agent_branch_parts(&assigned)?) };
            return Ok(RouteTarget { branch: assigned, coedited: false, create_agent_branch: create });
        }

        let n = next_agent_branch_number(
            &client,
            durable.iter().map(String::as_str).chain(map.values().map(BranchName::as_str)),
        )?;
        let branch = BranchName::parse(&format!("{AGENT_PREFIX}{client}/{n}")).map_err(|e| branch_error_to_bus(&e))?;
        map.insert(key, branch.clone());
        Ok(RouteTarget { branch, coedited: false, create_agent_branch: Some((client, n)) })
    }
}

impl Router for SessionRouter {
    fn branch(&self, principal: &Principal, channel: &dyn Channel, def: &CommandDef) -> Result<String, BusError> {
        Ok(self.target(principal, channel.session(), def.side_effect)?.branch.as_str().to_string())
    }

    fn request_branch(&self, principal: &Principal, channel: &dyn Channel) -> Result<String, BusError> {
        if principal.kind() == PrincipalKind::Agent {
            return Ok(self.target(principal, channel.session(), SideEffect::W1)?.branch.as_str().to_string());
        }
        Ok(self.open_branch_of(channel.session())?.as_str().to_string())
    }

    fn route(
        &self,
        principal: &Principal,
        channel: &dyn Channel,
        def: &CommandDef,
        journal: &dyn RecordJournal,
    ) -> Result<RouteTarget, BusError> {
        if principal.kind() == PrincipalKind::Agent && !is_read(def.side_effect) {
            let existing = journal.branch_names()?;
            return self.route_target(principal, channel.session(), def.side_effect, &existing);
        }
        self.target(principal, channel.session(), def.side_effect)
    }

    fn route_request(
        &self,
        principal: &Principal,
        channel: &dyn Channel,
        journal: &dyn RecordJournal,
    ) -> Result<RouteTarget, BusError> {
        if principal.kind() == PrincipalKind::Agent {
            let existing = journal.branch_names()?;
            return self.route_target(principal, channel.session(), SideEffect::W1, &existing);
        }
        Ok(RouteTarget { branch: self.open_branch_of(channel.session())?, coedited: false, create_agent_branch: None })
    }

    fn fork_source(&self, channel: &dyn Channel) -> Result<Option<BranchName>, BusError> {
        let open = self.open_branch_of(channel.session())?;
        Ok(Some(if open.owner() == Owner::Agent { self.working.clone() } else { open }))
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
