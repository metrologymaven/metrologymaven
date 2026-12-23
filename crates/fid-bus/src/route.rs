//! Branch routing, co-editing opt-in, optimistic concurrency, per-branch writer locks and
//! idempotency helpers. Spec node `CORE.BUS.ROUTE`.
//!
//! - **Branch selection (REQ-001..003):** [`SessionRouter`] routes every non-agent principal
//!   (`human`, `script`, `service`, `device`, `system`) to the branch its session has open
//!   (defaulting to the project's working branch). An `agent` principal's commit-class call
//!   checks first for a recorded co-editing opt-in on the session's open non-agent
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
use crate::handler::{CancelToken, Event};
use crate::pipeline::{is_read, CommitHook, CommitRecord, RecordJournal, Router, StagedFold, Watch};
use crate::principal::{forbidden, Channel, Principal, PrincipalKind, SessionKey};
use fid_canon::{digest as canon_digest, digest_bytes, CValue, Digest};
use fid_journal::branch::{
    BranchError, BranchEvent, BranchName, Branches, EntryOrigin as JournalOrigin, Owner, SessionId as JournalSessionId,
    AGENT_PREFIX, BRANCH_CREATED, BRANCH_PROTECTED, COEDITING_SET,
};
use fid_journal::promote::{BRANCH_PROMOTED, PROMOTE_BRANCH, PROMOTE_PROTECTED_BRANCH, PROTECTED_BRANCH_PROMOTED};
use fid_journal::{EntryHash, Journal, MAX_IDEMPOTENCY_KEY_BYTES as JOURNAL_MAX_IDEMPOTENCY_KEY_BYTES};
use fid_registry::CommandDef;
use fid_types::{CommandId, Digest as TypesDigest, SideEffect};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write as _};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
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

/// Validates an idempotency key: 1..=[`MAX_IDEMPOTENCY_KEY_BYTES`] UTF-8 bytes in Unicode NFC,
/// not whitespace-only, with no forbidden control, format, separator, private-use,
/// default-ignorable, unassigned or non-ASCII blank characters (`validation/schema` on failure).
pub fn validate_idempotency_key(key: &str) -> Result<(), BusError> {
    if key.trim().is_empty() {
        return Err(BusError::Validation(
            ValidationReason::Schema,
            Detail::new("idempotency_key must not be empty or whitespace-only"),
        ));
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
/// The format `s.<table_uuid>.<table_id>.<number>.<label_sha256_16hex>` is strictly ASCII
/// (`<= 97` bytes), valid for every bus-issued [`SessionKey`] (including spaces, slashes,
/// leading punctuation, Unicode NFC, and 256-byte labels), strictly injective over
/// `(table_id, number)` across every [`crate::principal::SessionTable`] in-process, and
/// isolated across process restarts via [`SessionKey::table_uuid`].
pub fn branch_session_id(session: &SessionKey) -> Result<JournalSessionId, BusError> {
    let label_hash = digest_bytes(session.label().as_str().as_bytes());
    let mut label_hex = String::with_capacity(16);
    for b in label_hash.0.iter().take(8) {
        let _ = write!(&mut label_hex, "{b:02x}");
    }
    let raw = format!("s.{}.{}.{}.{label_hex}", session.table_uuid(), session.table_id(), session.number());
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
/// (watching [`Watch::All`]), so `BranchCreated`, `BranchProtected`, `CoeditingSet` and every
/// branch head update fold atomically in exact lockstep with [`Journal::replay_branches`]
/// (`REQ-CORE.RPL.RECON.FOLD-008 (d)`).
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

    /// Puts `branches` in place of the table, for a replay that moves through a journal.
    pub fn replace(&self, branches: Branches) -> Result<(), BusError> {
        *self.lock_branches()? = branches;
        Ok(())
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

/// Whether `command` (without its major) adopts the work of one branch into another. Its entry
/// belongs on the target, whoever calls it.
pub fn is_promotion(command: &str) -> bool {
    [PROMOTE_BRANCH, PROMOTE_PROTECTED_BRANCH].contains(&command)
}

/// Whether an entry is a promotion and nothing else: what an agent may write to a branch that is
/// not its own (D-072).
fn is_promotion_entry(header: &fid_journal::EntryHeader, events: &[Event]) -> bool {
    let command = matches!(&header.body, fid_journal::HeaderBody::Command(c) if is_promotion(&c.id));
    let event = matches!(events, [e] if [BRANCH_PROMOTED, PROTECTED_BRANCH_PROMOTED].contains(&e.type_id().as_str()));
    command && event && !header.agent_coedited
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
        Watch::All
    }

    fn stage(&self) -> Result<Box<dyn StagedFold + '_>, BusError> {
        let copy = self.lock_branches()?.clone();
        Ok(Box::new(BranchStage { hook: self, copy }))
    }
}

impl StagedFold for BranchStage<'_> {
    fn precommit(&mut self, record: &CommitRecord<'_>, events: &[Event]) -> Result<(), BusError> {
        let hdr = record.header();
        // Defence-in-depth under the commit lock: verify `agent_coedited` and agent-on-non-agent
        // branch authority against the staged branch table before folding.
        if let Ok(bname) = BranchName::parse(&hdr.branch) {
            if matches!(hdr.body, fid_journal::HeaderBody::SessionHeader(_)) {
                if hdr.agent_coedited {
                    return Err(invariant("session_header entry cannot carry agent_coedited"));
                }
            } else if hdr.principal.kind == PrincipalKind::Agent {
                if bname.is_run() && !hdr.agent_coedited {
                    // The bus has read from the first entry of the branch that this agent started the run.
                } else if bname.owner() != Owner::Agent && !is_promotion_entry(hdr, events) {
                    let has_opt_in = self.copy.coediting(bname.as_str()).is_some_and(|set| !set.is_empty());
                    if !hdr.agent_coedited || !has_opt_in {
                        return Err(BusError::Policy(
                            PolicyReason::AgentWriteForbidden,
                            Detail::new(&format!(
                                "agent entry on non-agent branch {bname} requires agent_coedited and an active \
                                 co-editing opt-in"
                            )),
                        ));
                    }
                } else if hdr.agent_coedited {
                    return Err(invariant("agent_coedited cannot be set on an agent branch"));
                }
            } else if hdr.agent_coedited {
                return Err(invariant("non-agent entry cannot carry agent_coedited"));
            }
        }
        for (i, ev) in events.iter().enumerate() {
            let ty = ev.type_id().as_str();
            if !matches!(ty, BRANCH_CREATED | BRANCH_PROTECTED | COEDITING_SET) {
                continue;
            }
            let origin = JournalOrigin::of_event(hdr, i)
                .map_err(|e| invariant(&format!("branch fold origin at event {i}: {e}")))?;
            let branch_ev = BranchEvent::from_parts(ty, ev.body()).map_err(|e| branch_error_to_bus(&e))?;
            self.copy.apply(&origin, &branch_ev).map_err(|e| branch_error_to_bus(&e))?;
        }
        if let Ok(bname) = BranchName::parse(&hdr.branch) {
            if !hdr.body.says_who_works() && self.copy.get(bname.as_str()).is_some() {
                self.copy
                    .set_head(&bname, TypesDigest::from_bytes(record.hash().0))
                    .map_err(|e| branch_error_to_bus(&e))?;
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
    /// True iff an agent commits to a non-agent branch under a recorded co-editing
    /// opt-in (REQ-002).
    pub coedited: bool,
    /// True iff an agent adopts work into a non-agent branch (D-072). The entry goes there and
    /// holds the promotion and nothing else.
    pub promotion: bool,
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

/// An in-flight tentative `agent/<client>/<n>` reservation held between [`Router::route`] (or
/// [`Router::route_request`]) and commit/release.
///
/// Released on `dry_run`, pre-commit error, or `AppendOutcome::NotAppended`; promoted to
/// `committed` ONLY once the commit appends or reaches `AppendOutcome::Unknown`. If
/// [`SessionRouter::close_session`] runs while a call is still in flight, `session` becomes
/// `None` so `agent_branch_of` reports `None` while `branch` remains reserved until the
/// in-flight call finishes, preventing another session from colliding onto `agent/<client>/<n>`.
#[derive(Debug)]
struct TentativeReservation {
    session: Option<(u64, u64)>,
    branch: BranchName,
    in_flight: usize,
}

#[derive(Debug, Default)]
struct AgentBranchState {
    committed: BTreeMap<(u64, u64), BranchName>,
    tentative: Vec<TentativeReservation>,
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
    agent_branches: Mutex<AgentBranchState>,
    agent_clients: Mutex<AgentClients>,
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
            agent_branches: Mutex::new(AgentBranchState::default()),
            agent_clients: Mutex::new(BTreeMap::new()),
            branches: None,
        }
    }

    /// A router attached to authoritative [`BranchState`] (typically a [`BranchHook`]
    /// registered on the same [`crate::pipeline::Bus`]) so co-editing opt-ins and
    /// existing branches are observed deterministically.
    pub fn with_branches(working: BranchName, branches: Arc<dyn BranchState>) -> SessionRouter {
        SessionRouter {
            working,
            open: Mutex::new(BTreeMap::new()),
            agent_branches: Mutex::new(AgentBranchState::default()),
            agent_clients: Mutex::new(BTreeMap::new()),
            branches: Some(branches),
        }
    }

    fn open_map(&self) -> Result<MutexGuard<'_, OpenBranches>, BusError> {
        self.open.lock().map_err(|_| invariant("the session router's open-branch lock is poisoned"))
    }

    fn agent_branch_state(&self) -> Result<MutexGuard<'_, AgentBranchState>, BusError> {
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

    /// The committed `agent/<client>/<n>` branch currently bound to `session`, if any.
    /// Returns `None` for tentative (uncommitted / dry-run / failed) allocations.
    pub fn agent_branch_of(&self, session: &SessionKey) -> Result<Option<BranchName>, BusError> {
        Ok(self.agent_branch_state()?.committed.get(&session_id(session)).cloned())
    }

    /// For a replay (D-107): the calls of `session` go to the agent branch `branch`, as if the session had
    /// committed there before. If the branch does not exist yet, the next commit creates it.
    pub(crate) fn assume_agent_branch(&self, session: &SessionKey, branch: BranchName) -> Result<(), BusError> {
        self.agent_branch_state()?.committed.insert(session_id(session), branch);
        Ok(())
    }

    /// Forgets the open branch, any committed agent branch, and any bound agent client name
    /// for `session` (call when the session ends). Active in-flight tentative reservations keep
    /// their branch name reserved until the in-flight call finishes so another session cannot
    /// collide onto `agent/<client>/<n>`.
    pub fn close_session(&self, session: &SessionKey) -> Result<(), BusError> {
        let key = session_id(session);
        self.open_map()?.remove(&key);
        {
            let mut state = self.agent_branch_state()?;
            state.committed.remove(&key);
            for res in &mut state.tentative {
                if res.session == Some(key) {
                    res.session = None;
                }
            }
        }
        self.agent_client_map()?.remove(&key);
        Ok(())
    }

    /// The branch `session` has open.
    pub fn open_branch_of(&self, session: &SessionKey) -> Result<BranchName, BusError> {
        Ok(self.open_map()?.get(&session_id(session)).cloned().unwrap_or_else(|| self.working.clone()))
    }

    /// Pure routing query (`REQ-001..003`) without an external journal branch list; uses
    /// attached [`BranchState`], committed session bindings, and active in-flight reservations
    /// without mutating router state.
    pub fn target(
        &self,
        principal: &Principal,
        session: &SessionKey,
        class: SideEffect,
    ) -> Result<RouteTarget, BusError> {
        self.route_target(principal, session, class, &[])
    }

    /// Pure routing query against `existing_branches` from the durable journal plus any
    /// attached [`BranchState`], committed session bindings, and active in-flight reservations
    /// without mutating router state (`REQ-001..003`).
    pub fn route_target(
        &self,
        principal: &Principal,
        session: &SessionKey,
        class: SideEffect,
        existing_branches: &[String],
    ) -> Result<RouteTarget, BusError> {
        self.route_target_inner(principal, session, class, existing_branches, false)
    }

    /// Core routing logic; when `reserve` is `true`, creates or increments a tentative
    /// reservation whenever `RouteTarget::create_agent_branch` is `Some(..)`, which the bus
    /// MUST either confirm on commit/unknown or release on `dry_run`/pre-commit failure.
    fn route_target_inner(
        &self,
        principal: &Principal,
        session: &SessionKey,
        class: SideEffect,
        existing_branches: &[String],
        reserve: bool,
    ) -> Result<RouteTarget, BusError> {
        let open = self.open_branch_of(session)?;
        if is_read(class) || principal.kind() != PrincipalKind::Agent {
            return Ok(RouteTarget { branch: open, coedited: false, promotion: false, create_agent_branch: None });
        }

        let branches_table = match &self.branches {
            Some(bs) => Some(bs.branches()?),
            None => None,
        };

        // 0. The bus of a program run works on the branch of the run alone (D-072). That the agent started it
        // is checked by the bus itself.
        if open.is_run() {
            return Ok(RouteTarget { branch: open, coedited: false, create_agent_branch: None, promotion: false });
        }

        // 1. Check recorded co-editing opt-in first (REQ-002, AC-2).
        // Never swallow errors from `branch_session_id`.
        if open.owner() != Owner::Agent {
            if let Some(ref table) = branches_table {
                if let Some(allowed) = table.coediting(open.as_str()) {
                    let sid = branch_session_id(session)?;
                    if allowed.contains(&sid) {
                        return Ok(RouteTarget {
                            branch: open,
                            coedited: true,
                            promotion: false,
                            create_agent_branch: None,
                        });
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

        let mut state = self.agent_branch_state()?;
        if let Some(assigned) = state.committed.get(&key).cloned() {
            let create =
                if durable.contains(assigned.as_str()) { None } else { Some(parse_agent_branch_parts(&assigned)?) };
            if reserve && create.is_some() {
                if let Some(res) = state.tentative.iter_mut().find(|r| r.session == Some(key) && r.branch == assigned) {
                    res.in_flight = res.in_flight.saturating_add(1);
                } else {
                    state.tentative.push(TentativeReservation {
                        session: Some(key),
                        branch: assigned.clone(),
                        in_flight: 1,
                    });
                }
            }
            return Ok(RouteTarget {
                branch: assigned,
                coedited: false,
                promotion: false,
                create_agent_branch: create,
            });
        }

        if let Some(idx) = state.tentative.iter().position(|r| r.session == Some(key)) {
            let assigned =
                state.tentative.get(idx).map(|r| r.branch.clone()).ok_or_else(|| invariant("missing reservation"))?;
            let create =
                if durable.contains(assigned.as_str()) { None } else { Some(parse_agent_branch_parts(&assigned)?) };
            if reserve && create.is_some() {
                if let Some(res) = state.tentative.get_mut(idx) {
                    res.in_flight = res.in_flight.saturating_add(1);
                }
            }
            return Ok(RouteTarget {
                branch: assigned,
                coedited: false,
                promotion: false,
                create_agent_branch: create,
            });
        }

        let n = next_agent_branch_number(
            &client,
            durable
                .iter()
                .map(String::as_str)
                .chain(state.committed.values().map(BranchName::as_str))
                .chain(state.tentative.iter().map(|r| r.branch.as_str())),
        )?;
        let branch = BranchName::parse(&format!("{AGENT_PREFIX}{client}/{n}")).map_err(|e| branch_error_to_bus(&e))?;
        if reserve {
            state.tentative.push(TentativeReservation { session: Some(key), branch: branch.clone(), in_flight: 1 });
        }
        Ok(RouteTarget { branch, coedited: false, promotion: false, create_agent_branch: Some((client, n)) })
    }

    fn release_tentative(&self, session: &SessionKey, branch: &BranchName) {
        self.release_tentative_key(session_id(session), branch);
    }

    fn release_tentative_key(&self, key: (u64, u64), branch: &BranchName) {
        let mut state = self.agent_branches.lock().unwrap_or_else(PoisonError::into_inner);
        let idx = state
            .tentative
            .iter()
            .position(|r| r.session == Some(key) && r.branch == *branch)
            .or_else(|| state.tentative.iter().position(|r| r.session.is_none() && r.branch == *branch));
        if let Some(i) = idx {
            let remove = match state.tentative.get_mut(i) {
                Some(res) => {
                    res.in_flight = res.in_flight.saturating_sub(1);
                    res.in_flight == 0
                }
                None => false,
            };
            if remove {
                state.tentative.remove(i);
            }
        }
    }

    fn confirm_tentative(&self, session: &SessionKey, branch: &BranchName) {
        self.confirm_tentative_key(session_id(session), branch);
    }

    fn confirm_tentative_key(&self, key: (u64, u64), branch: &BranchName) {
        let mut state = self.agent_branches.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(i) = state.tentative.iter().position(|r| r.session == Some(key) && r.branch == *branch) {
            let remove = match state.tentative.get_mut(i) {
                Some(res) => {
                    res.in_flight = res.in_flight.saturating_sub(1);
                    res.in_flight == 0
                }
                None => false,
            };
            if remove {
                state.tentative.remove(i);
            }
            state.committed.insert(key, branch.clone());
        } else if let Some(i) = state.tentative.iter().position(|r| r.session.is_none() && r.branch == *branch) {
            // `close_session` ran while this commit was in flight: drop the reservation now that
            // the branch is durable, and do NOT re-bind the closed session in `committed`.
            let remove = match state.tentative.get_mut(i) {
                Some(res) => {
                    res.in_flight = res.in_flight.saturating_sub(1);
                    res.in_flight == 0
                }
                None => false,
            };
            if remove {
                state.tentative.remove(i);
            }
        }
    }
}

/// Opaque, copyable identifier of a bus session `(table_id, session_number)` used to release
/// or confirm a tentative `agent/<client>/<n>` branch reservation across thread boundaries
/// for long-running commands (`CORE.BUS.PIPE.STAGE` REQ-004). Constructed only inside
/// `fid-bus` from a bus-issued [`SessionKey`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionHandle {
    table_id: u64,
    number: u64,
}

impl SessionHandle {
    pub(crate) fn from_session(session: &SessionKey) -> Self {
        SessionHandle { table_id: session.table_id(), number: session.number() }
    }

    pub(crate) fn key(self) -> (u64, u64) {
        (self.table_id, self.number)
    }
}

impl Router for SessionRouter {
    fn review_branch(&self, channel: &dyn Channel) -> Result<Option<BranchName>, BusError> {
        Ok(self.agent_branch_of(channel.session())?.or_else(|| channel.review_branch().cloned()))
    }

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
            if is_promotion(&def.id) {
                let open = self.fork_source(channel)?.unwrap_or_else(|| self.working.clone());
                return Ok(RouteTarget { branch: open, coedited: false, promotion: true, create_agent_branch: None });
            }
            let existing = journal.branch_names()?;
            return self.route_target_inner(principal, channel.session(), def.side_effect, &existing, true);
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
            return self.route_target_inner(principal, channel.session(), SideEffect::W1, &existing, true);
        }
        Ok(RouteTarget {
            branch: self.open_branch_of(channel.session())?,
            coedited: false,
            promotion: false,
            create_agent_branch: None,
        })
    }

    fn fork_source(&self, channel: &dyn Channel) -> Result<Option<BranchName>, BusError> {
        let open = self.open_branch_of(channel.session())?;
        Ok(Some(if open.owner() == Owner::Agent { self.working.clone() } else { open }))
    }

    fn release_tentative_branch(&self, channel: &dyn Channel, branch: &BranchName) {
        self.release_tentative(channel.session(), branch);
    }

    fn confirm_agent_branch(&self, channel: &dyn Channel, branch: &BranchName) {
        self.confirm_tentative(channel.session(), branch);
    }

    fn promoted(&self, source: &BranchName) {
        let mut state = self.agent_branches.lock().unwrap_or_else(PoisonError::into_inner);
        state.committed.retain(|_, branch| branch != source);
    }

    fn release_tentative_branch_by_handle(&self, session: SessionHandle, branch: &BranchName) {
        self.release_tentative_key(session.key(), branch);
    }

    fn confirm_agent_branch_by_handle(&self, session: SessionHandle, branch: &BranchName) {
        self.confirm_tentative_key(session.key(), branch);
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

/// How often a caller that waits for a branch looks whether it was cancelled.
const CANCEL_POLL: Duration = Duration::from_millis(50);

/// One branch's ticket counters: `next` is the next ticket to hand out, `serving` the ticket
/// that holds the branch. `next - serving` callers, without those that `left`, hold or wait for it.
#[derive(Debug, Default)]
struct Queue {
    next: u64,
    serving: u64,
    /// Tickets whose callers have given up waiting.
    left: BTreeSet<u64>,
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

impl LocksInner {
    /// Ends the turn that is served on `branch` and begins the next one whose caller still waits.
    fn pass_on(&self, branch: &str) {
        let mut queues = self.queues();
        let empty = match queues.get_mut(branch) {
            Some(q) => {
                q.serving = q.serving.saturating_add(1);
                while q.left.remove(&q.serving) {
                    q.serving = q.serving.saturating_add(1);
                }
                q.serving >= q.next
            }
            None => false,
        };
        if empty {
            queues.remove(branch);
        }
        drop(queues);
        self.turn.notify_all();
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
        self.acquire_unless(branch, &CancelToken::never())
    }

    /// [`BranchLocks::acquire`] that gives up with `cancelled/requested` once `cancel` is set (REQ-009).
    /// The callers behind it keep their order.
    pub fn acquire_unless(&self, branch: &BranchName, cancel: &CancelToken) -> Result<BranchTicket, BusError> {
        let mut place = {
            let mut queues = self.inner.queues();
            let queue = queues.entry(branch.as_str().to_string()).or_default();
            let ticket = queue.next;
            queue.next = ticket.checked_add(1).ok_or_else(|| invariant("branch ticket counter overflow"))?;
            Place { inner: &self.inner, branch: branch.as_str(), ticket, waits: true }
        };
        loop {
            // The flag may be code of the caller, so no lock is held here.
            cancel.check("cancel requested while the call waited for the branch")?;
            let mut queues = self.inner.queues();
            let served = |queues: &BTreeMap<String, Queue>| {
                let queue = queues.get(branch.as_str());
                queue
                    .map(|q| q.serving == place.ticket)
                    .ok_or_else(|| invariant("a branch queue vanished while a ticket was waiting"))
            };
            while !served(&queues)? {
                if !cancel.can_be_set() {
                    queues = self.inner.turn.wait(queues).unwrap_or_else(PoisonError::into_inner);
                    continue;
                }
                // Nobody wakes this thread when the flag is set.
                queues = self.inner.turn.wait_timeout(queues, CANCEL_POLL).unwrap_or_else(PoisonError::into_inner).0;
                break;
            }
            if served(&queues)? {
                break;
            }
        }
        place.waits = false;
        Ok(BranchTicket { inner: Arc::clone(&self.inner), branch: branch.as_str().to_string() })
    }

    /// How many callers hold or wait for `branch` (0 when it is free).
    pub fn queued(&self, branch: &str) -> u64 {
        self.inner
            .queues()
            .get(branch)
            .map_or(0, |q| q.next.saturating_sub(q.serving).saturating_sub(q.left.len() as u64))
    }
}

impl Drop for BranchTicket {
    fn drop(&mut self) {
        self.inner.pass_on(&self.branch);
    }
}

/// A place in the queue of a branch. Dropped while it still waits, also by a panic, it is given up.
struct Place<'a> {
    inner: &'a LocksInner,
    branch: &'a str,
    ticket: u64,
    waits: bool,
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        if !self.waits {
            return;
        }
        let mut queues = self.inner.queues();
        match queues.get_mut(self.branch) {
            Some(q) if q.serving != self.ticket => {
                q.left.insert(self.ticket);
            }
            // Its turn has come in the meantime.
            _ => {
                drop(queues);
                self.inner.pass_on(self.branch);
            }
        }
    }
}
