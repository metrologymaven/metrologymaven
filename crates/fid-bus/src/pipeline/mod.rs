//! `Bus::execute`: stage order, the all-or-nothing commit, reads to the Activity Log, dry run
//! and the handler-only path of recompute. Spec node `CORE.BUS.PIPE.STAGE`.
//!
//! [`Bus::execute`] is a straight-line function with an early return on the first error. A
//! call runs these stages, each at most once and in this order (REQ-001):
//!
//! 1. **resolve**: the principal is derived from the channel (never from the parameters),
//!    then [`CommandTable::resolve_id`];
//! 2. **validate**: [`Resolved::validate_value`] against the call's [`StateView`]; a read
//!    (R0, R1) that carries `expected_head`, `idempotency_key` or `consumed_r1` is
//!    `validation/schema`, since a read has no branch head to guard and no entry to carry
//!    them;
//! 3. **authorise**: [`crate::policy::fs::check_raw_paths`] and
//!    [`crate::policy::fs::check_handles`] (CORE.BUS.POL.FS REQ-001, REQ-029), then
//!    [`authorise`] (projection, approval and class checks): run, run as an approval, or
//!    file a pending request;
//! 4. **precondition**: [`Resolved::check_preconditions`];
//! 5. **route** (commit classes only): the route target from the injected [`Router`]
//!    ([`crate::route::SessionRouter`] in production); then the bus's own check, independent
//!    of the router, that the name is a valid branch name (`validation/bad_branch_name`) and
//!    that an `agent` principal's branch is either in the `agent/` namespace or carries an
//!    independently verified co-editing opt-in (`policy/agent_write_forbidden`); then
//!    the branch's FIFO writer ticket ([`BranchLocks`], CORE.BUS.ROUTE REQ-005), held until
//!    the call returns; then, under it, the guards: idempotency check (REQ-006..008, replaying
//!    matching committed calls before `expected_head` and refusing mismatched arguments with
//!    `idempotency_mismatch/args_digest_differs`), `expected_head`
//!    (`conflict/expected_head_mismatch`, naming the current head) and the call's view, which
//!    must be at the branch head (or fork head for a lazily created agent branch,
//!    `conflict/head_moved`);
//! 6. **handler** and 7. **effects**: the handler of the command and the effects check
//!    against its definition (CORE.BUS.PIPE.HANDLER), as two stages;
//! 8. **commit** (commit classes only): one entry, all or nothing (below).
//!
//! A filed pending request (REQ-003) runs resolve, validate, authorise, route and commit: the
//! route stage applies the same agent-branch check and guards to the request branch, the
//! commit holds only the `request.file_request@1` entry of [`Filing::commit`], and the handler
//! is never called. An R0 or R1 command (REQ-006) skips route and commit: its call record is
//! handed to the Activity Log writer ([`Streams::complete_call`], CORE.JRN.STREAM.ALOG), which
//! stores it only while a recording session is active or for a Command Program step, and
//! nothing is written to the Record Journal. With `dry_run` (REQ-008) the call stops after the
//! effects check and returns the events it would commit; a call that would file a request
//! returns [`CommandResult::WouldFile`] after the route stage, so a dry run reports the same
//! route refusal or conflict a real filing would.
//!
//! **Locks (CORE.BUS.ROUTE).** A commit-class call holds its branch's ticket from the route
//! stage to its return, so one branch has one writer at a time, served in arrival order, and
//! the view a call was decided against cannot be overtaken by another bus commit to the same
//! branch. Inside that, every commit of one [`Bus`] (any branch) runs under the bus-wide
//! commit lock, because the hooks are bus-wide. Order: branch ticket, then commit lock, never
//! the reverse; one ticket per call (`crate::route` module docs).
//!
//! **Commit (REQ-002, REQ-CORE.RPL.RECON.FOLD-008 (d)).** Every commit of one [`Bus`] runs
//! under its commit lock:
//!
//! 1. read the stream tail, then the branch head; the head must still be the one the call
//!    was decided against (the view's head), else `conflict/head_moved`; then take the entry
//!    time ([`BusEnv::now`]), so entry times follow commit order;
//! 2. build the entry with fresh salts at the next sequence number, so its hash is known
//!    before it is appended;
//! 3. stage every watching hook and run its precommit on the built entry
//!    ([`CommitHook::stage`], [`StagedFold::precommit`]); a refusal aborts;
//! 4. append with `expected_prev` set to the tail read in step 1 and the salts of step 2
//!    (atomically with its `idempotency` row when an `idempotency_key` is present), so
//!    the appended entry is byte-identical to the one the hooks judged, and an append that
//!    landed meanwhile (from anywhere) makes it fail with `conflict/head_moved`; the returned
//!    hash must equal the built one;
//! 5. install every staged hook state ([`StagedFold::install`]).
//!
//! Reading the tail before the branch head and appending only on that tail makes steps 1 to
//! 4 a compare-and-swap: nothing can land between the check and the append. A failure in
//! steps 1 to 3, or an append refused with a known outcome ([`AppendOutcome::NotAppended`]:
//! a head that moved, a clock refusal, a read-only store), appends nothing and leaves the bus
//! usable (REQ-002). The
//! bus is poisoned, so every later commit, commit-class dry run and filing is
//! `internal/invariant_violated` until the project is reopened, when the folded state may no
//! longer match the journal: an append whose outcome is unknown ([`AppendOutcome::Unknown`]:
//! a failed or interrupted COMMIT, a chain that no longer verifies), a hash
//! mismatch, an install refusal, or a panic while the commit lock was held (a panicking hook
//! poisons the lock). Reopening the project rebuilds every hook atomically from the journal
//! via [`Bus::rebuild_hooks`]; a verification or fold refusal aborts without modifying live hook
//! state.
//!
//! **Entry contents.** Command `id@major`, class, determinism, the seed of the call
//! ([`BusEnv::seed`]), the arguments as entered ([`Validated::entry_params`]), the events
//! (optional `BranchCreated` from `bus_route`, the handler's, then the `RequestApproved` of
//! an approval, then optional W3 `BranchProtected` from `bus_release`), the algorithm IDs of
//! literal normalisation, the `consumed_r1` digests (REQ-007; the journal tags them `r1_result`),
//! the principal as derived, `ai_assistance` `executed` for an agent, `agent_coedited` for a
//! co-edited agent commit, the logical parent (the
//! branch head or fork head, none on an empty branch), the entities that the commit changes with
//! their digests (the outputs, if the bus has an [`OutputSource`]), the entry time taken under the
//! commit lock and,
//! for a command registered with [`Bus::set_reason_param`], that parameter as the entry's
//! `reason`. A bus with a replay context ([`Bus::set_replay_context`], D-076) adds what the call
//! observed and decided. With a [`SessionStart`] (D-077) the first commit of the bus appends the
//! `session_header` directly before its entry; the hooks judge both before either is appended. The stage writes no `human_assertion` and no `promoted_from`.
//!
//! [`Bus::run_handlers_as_system`] (REQ-009) runs resolve, validate, precondition, handler and
//! effects for each listed command against one view and commits nothing; only a `system`
//! principal may call it (`policy/system_only`).
//!
//! **Commands that append their own entry.** The first entries of a new project go to that
//! project's journal, and the source's entry of a save-as must follow the rename of the copy under
//! one commit lock ([`crate::handler::OWN_ENTRY_COMMANDS`]). For these two commands stages 1 to 7
//! run as for any other, the commit lock is held around the handler, and stage 8 appends nothing:
//! the entry in the result is the one the handler names. No other command can do this.
//!
//! **Deferred to other leaves** (see the leaf's NODE.md): `human_assertion` (`TRUST.ESIG`),
//! `promoted_from`/`head_move` (`CORE.JRN.BR.PROMO`), and multi-entry leading session headers
//! (`CORE.PRJ.CONT.LIFE` Part 2). Appends made outside the bus (not through [`Bus::execute`])
//! are not seen by the hooks until [`Bus::rebuild_hooks`] runs.
//!
//! Every error is from the bus error catalogue; this module adds no code or reason.
//! Determinism D0: no clock or randomness of its own (time, seed and request IDs come from
//! [`BusEnv`], salts from the journal's OS salt source).

mod egress;
mod head_move;
mod hooks;
mod jobs;
mod outputs;
mod promote;
mod rebuild;
mod session;

pub use egress::{EgressConfig, HandshakeHostsSource};
pub use hooks::{CommitHook, CommitRecord, StagedFold, Watch};
pub use jobs::{
    BusJobClass, BusJobOpts, ExecuteExtras, JobCommit, JobMeta, JobScheduler, JobWork, JobWorkOutput,
    StateSnapshotProvider, SubmittedJob,
};
pub use outputs::OutputSource;
pub use session::SessionStart;

use crate::error::{
    BusError, ConflictReason, Detail, IdempotencyMismatchReason, InternalReason, PolicyReason, PreconditionReason,
    ValidationReason,
};
use crate::handler::{
    effects_check, own_entry, run_stage_extended, CancelToken, CheckedEvents, CheckedOutcome, Event, EventType,
    ExecCaps, HandlerCtx, HandlerError, HandlerSet, StateView,
};
use crate::observe::{CallRecord, EGRESS_RESPONSE, KEPT_ARGUMENTS, REQUEST_ID_KIND};
use crate::policy::egress::{permits_network, EgressApproval, EgressDecision, SEND_COMMAND};
use crate::policy::fs::{check_handles, check_paths, has_raw_path, no_full_paths};
use crate::policy::projection::{
    approved_request, asked_command, authorise, authorise_projection, is_mcp_channel, Ask, Decision, EntryOrigin,
    Filing, RecordContext, RequestBook, RequestId, APPROVE_REQUEST, FILE_REQUEST, REQUEST_APPROVED, REQUEST_FILED,
};
use crate::principal::{Channel, ChannelKind, JournalAppend, Principal, PrincipalKind, SessionTable};
use crate::route::{
    args_digest, branch_error_to_bus, branch_session_id, check_expected_head, validate_idempotency_key, BranchLocks,
    BranchState, BranchTicket, IdempotencyDecision, RouteTarget, SessionHandle,
};
use crate::validate::{CommandTable, Validated};
use egress::{authorise_egress, execute_egress_send, run_stage_with_permits};
use fid_canon::{
    digest as canon_digest, digest_bytes, parse_with_limits, to_canonical_bytes, CValue, Digest, MAX_DEPTH,
};
use fid_journal::branch::{
    plan_agent_branch, release_protection, BranchName, Branches, EntryOrigin as JournalOrigin, EventSource, Owner,
    SessionId as JournalSessionId, AGENT_PREFIX, MAIN,
};
use fid_journal::stream::{CallOutcome, Locality, ProgramStepRef, Streams, ACTIVITY_STREAM};
use fid_journal::verify::MAX_PAYLOAD_BYTES;
use fid_journal::{
    build, idempotency_no_result_digest, AiAssistance, AppendRequest, CommandDraft, DraftBody, Entry, EntryDraft,
    EntryHash, EntryTime, IdempotencyRecord, IdempotencyWrite, Journal, JournalError, Manifests, OsSalts,
    RecordedSalts, ReplayRecord, VerifiedEntry, GENESIS_PREV, MAX_BLOBS, MAX_IDEMPOTENCY_RESULT_BYTES,
};
use fid_registry::{CommandDef, PredContext};
use fid_types::{CommandId, Digest as TypesDigest, SideEffect};
use fid_uuid::Uuid;
use hooks::Hooks;
use jobs::{
    build_submitted_job, check_prepared_allowed, resolve_owned_view, DeferredCommitState, DeferredMode,
    DeferredReadState, OwnedReservationGuard, PreparedBatch,
};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

// ------------------------------------------------------------------ stages

/// The stages of [`Bus::execute`], in their fixed order (REQ-001).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stage {
    Resolve,
    Validate,
    Authorise,
    Precondition,
    Route,
    Handler,
    Effects,
    Commit,
}

impl Stage {
    /// Every stage, in order.
    pub const ALL: &'static [Stage] = &[
        Stage::Resolve,
        Stage::Validate,
        Stage::Authorise,
        Stage::Precondition,
        Stage::Route,
        Stage::Handler,
        Stage::Effects,
        Stage::Commit,
    ];

    /// The stable name: `resolve`, `validate`, `authorise`, `precondition`, `route`,
    /// `handler`, `effects`, `commit`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Stage::Resolve => "resolve",
            Stage::Validate => "validate",
            Stage::Authorise => "authorise",
            Stage::Precondition => "precondition",
            Stage::Route => "route",
            Stage::Handler => "handler",
            Stage::Effects => "effects",
            Stage::Commit => "commit",
        }
    }
}

impl fmt::Display for Stage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Called as each stage starts (the spec's test probe, AC-1, AC-2). It can only refuse: an
/// error is returned as that stage's error and no later stage runs. The default probe does
/// nothing.
pub trait StageProbe: Send + Sync {
    /// `stage` is about to run.
    fn enter(&self, stage: Stage) -> Result<(), BusError>;
}

struct NoProbe;

impl StageProbe for NoProbe {
    fn enter(&self, _stage: Stage) -> Result<(), BusError> {
        Ok(())
    }
}

// ------------------------------------------------------------------ invocation and result

/// One command invocation, as a surface builds it. The principal is not part of it: the bus
/// derives it from the channel.
#[derive(Debug, Clone, PartialEq)]
pub struct Invocation {
    /// The command `name@major`.
    pub command: CommandId,
    /// The parameter document as entered.
    pub params: CValue,
    /// Commit only if the branch head is this (`conflict/expected_head_mismatch`). Checked at
    /// the route stage, also for a filing and a dry run; a read carrying it is
    /// `validation/schema`.
    pub expected_head: Option<Digest>,
    /// Per-branch idempotency key (CORE.BUS.ROUTE REQ-006..008); a read carrying it is
    /// `validation/schema`.
    pub idempotency_key: Option<String>,
    /// Stop after the effects check and return the events (REQ-008).
    pub dry_run: bool,
    /// The pending request a person approves with this call (CORE.BUS.POL.PROJ).
    pub approval_of: Option<RequestId>,
    /// Digests of R1 results this W-class call consumed (REQ-007); a read carrying any is
    /// `validation/schema`. A filing does not carry them: the approved call that runs the
    /// command does.
    pub consumed_r1: Vec<Digest>,
    /// The Command Program step this call is part of (D-031).
    pub program_step: Option<ProgramStepRef>,
    /// The host makes this call itself for a program run that it carries out. So the call may create the branch of
    /// the run, and write down what happened with a command that agents do not see. No caller of a port can say
    /// so: [`crate::port::LocalPort::call_for_run`] is for the host alone.
    pub for_run: bool,
}

impl Invocation {
    /// A plain call of `command` with `params`: no guard, key, dry run, approval, R1 digests
    /// or program step.
    pub fn new(command: CommandId, params: CValue) -> Invocation {
        Invocation {
            command,
            params,
            expected_head: None,
            idempotency_key: None,
            dry_run: false,
            approval_of: None,
            consumed_r1: Vec::new(),
            program_step: None,
            for_run: false,
        }
    }
}

/// What [`Bus::execute`] returns.
#[derive(Debug, Clone, PartialEq)]
pub enum CommandResult {
    /// The command ran. `result` is the handler's result value
    /// ([`crate::handler::Handler::run_with_result`]); `events` are the committed events (for
    /// a read, the checked events, written nowhere); `entry` is the Record Journal entry of a
    /// commit class, `None` for a read; `activity` is the Activity Log hand-off of a read.
    Done { result: Option<CValue>, events: Vec<Event>, entry: Option<EntryHash>, activity: Option<CallOutcome> },
    /// A long-running command passed the route stage and was submitted to the [`JobScheduler`]
    /// (`REQ-004`, `AC-4`); Stage 7+8 run strictly after the job ends `succeeded`.
    Job { job_id: Uuid },
    /// A pending request was filed instead of running the command (REQ-003).
    Pending { request_id: RequestId, entry: EntryHash },
    /// Dry run: the events a real run would commit (REQ-008), and the answer of a handler that has one
    /// for a dry run ([`crate::handler::Handler::answers_dry_run`]).
    DryRun { events: Vec<Event>, answer: Option<CValue> },
    /// Dry run of a call that would file a pending request for `command`.
    WouldFile { command: CommandId },
}

/// The per-call context: the session table the principal is derived from, the channel, the
/// state the call runs against and the precondition roots besides `params`.
///
/// `view` is the state at the head of the branch the call commits to: its
/// [`StateView::head`] is that branch's head ([`GENESIS_PREV`] for a branch with no entry),
/// and the commit stage checks the branch is still there when it commits.
pub struct Call<'a> {
    pub sessions: &'a SessionTable,
    pub channel: &'a dyn Channel,
    pub view: &'a dyn StateView,
    pub roots: &'a dyn PredContext,
}

/// One command of [`Bus::run_handlers_as_system`].
#[derive(Debug, Clone, PartialEq)]
pub struct SystemCall {
    pub command: CommandId,
    pub params: CValue,
}

// ------------------------------------------------------------------ injected parts

/// The route stage's branch choice; [`crate::route::SessionRouter`] implements CORE.BUS.ROUTE's
/// rules. The bus does not trust it on agent writes: whatever a router returns, an `agent`
/// principal's commit or request branch must start with `agent/`, or carry a co-editing
/// opt-in independently verified against authoritative [`BranchState`], else
/// `policy/agent_write_forbidden`.
pub trait Router: Send + Sync {
    /// The branch a call of `def` by `principal` on `channel` commits to (for a read: the
    /// branch its call record names).
    fn branch(&self, principal: &Principal, channel: &dyn Channel, def: &CommandDef) -> Result<String, BusError>;
    /// The branch a pending request filed by `principal` is committed to.
    fn request_branch(&self, principal: &Principal, channel: &dyn Channel) -> Result<String, BusError>;

    /// The already committed branch of this agent session, if any.
    /// Reads must neither create nor reserve a branch.
    fn review_branch(&self, _channel: &dyn Channel) -> Result<Option<BranchName>, BusError> {
        Ok(None)
    }

    /// Full routing decision (`CORE.BUS.ROUTE` REQ-001..003): target branch, co-editing flag,
    /// and lazy agent-branch creation info. Default delegates to [`Router::branch`].
    fn route(
        &self,
        principal: &Principal,
        channel: &dyn Channel,
        def: &CommandDef,
        _journal: &dyn RecordJournal,
    ) -> Result<RouteTarget, BusError> {
        let raw = self.branch(principal, channel, def)?;
        let branch = BranchName::parse(&raw).map_err(|e| {
            BusError::Validation(ValidationReason::BadBranchName, Detail::new(&format!("routed branch: {e}")))
        })?;
        Ok(RouteTarget { branch, coedited: false, promotion: false, create_agent_branch: None })
    }

    /// Full routing decision for a pending request filing. Default delegates to
    /// [`Router::request_branch`].
    fn route_request(
        &self,
        principal: &Principal,
        channel: &dyn Channel,
        _journal: &dyn RecordJournal,
    ) -> Result<RouteTarget, BusError> {
        let raw = self.request_branch(principal, channel)?;
        let branch = BranchName::parse(&raw).map_err(|e| {
            BusError::Validation(ValidationReason::BadBranchName, Detail::new(&format!("routed branch: {e}")))
        })?;
        Ok(RouteTarget { branch, coedited: false, promotion: false, create_agent_branch: None })
    }

    /// The session's working/open branch from which a lazily created `agent/<client>/<n>`
    /// branch forks on first use (`None` defaults to `main`).
    fn fork_source(&self, _channel: &dyn Channel) -> Result<Option<BranchName>, BusError> {
        Ok(None)
    }

    /// Releases a tentative `agent/<client>/<n>` reservation when a call routed with
    /// `create_agent_branch: Some(..)` finishes without committing (`dry_run`, pre-commit error,
    /// or `AppendOutcome::NotAppended`). Default is a no-op.
    fn release_tentative_branch(&self, _channel: &dyn Channel, _branch: &BranchName) {}

    /// Confirms a tentative `agent/<client>/<n>` reservation once its commit has appended (or
    /// reached `AppendOutcome::Unknown`). Default is a no-op.
    fn confirm_agent_branch(&self, _channel: &dyn Channel, _branch: &BranchName) {}

    /// All of `source` has been promoted, by whomever. The next commit of the session that works on it
    /// begins a new branch from the target, so that it can be promoted as well. Default is a no-op.
    fn promoted(&self, _source: &BranchName) {}

    /// Cross-thread equivalent of [`Router::release_tentative_branch`] keyed by an owned
    /// [`SessionHandle`] for long-running commands (`CORE.BUS.PIPE.STAGE` REQ-004). Default is
    /// a no-op.
    fn release_tentative_branch_by_handle(&self, _session: SessionHandle, _branch: &BranchName) {}

    /// Cross-thread equivalent of [`Router::confirm_agent_branch`] keyed by an owned
    /// [`SessionHandle`] for long-running commands (`CORE.BUS.PIPE.STAGE` REQ-004). Default is
    /// a no-op.
    fn confirm_agent_branch_by_handle(&self, _session: SessionHandle, _branch: &BranchName) {}
}

/// The Record Journal as the commit stage uses it. [`Journal`] implements it.
pub trait RecordJournal: Send + Sync {
    /// The stream tail `(seq, hash)`, `None` for an empty stream.
    fn tail(&self) -> Result<Option<(u64, Digest)>, BusError>;
    /// The hash of the last entry on `branch`, `None` if it has none.
    fn branch_head(&self, branch: &str) -> Result<Option<Digest>, BusError>;
    /// Appends one entry. With `expected_prev` set, a tail that moved is `conflict/head_moved`.
    /// A failure says whether its outcome is known ([`AppendFailure`]); an implementation
    /// reports every failure whose outcome it does not know as [`AppendOutcome::Unknown`].
    fn append(&self, req: AppendRequest) -> Result<EntryHash, AppendFailure>;

    /// The hash of the first entry on `branch`, `None` if it has none of its own. Default fails, so that a
    /// journal which cannot say it lets no agent write on the branch of a run.
    fn first_on_branch(&self, branch: &str) -> Result<Option<Digest>, BusError> {
        let what = format!("this journal does not say which entry of {branch} is the first");
        Err(BusError::Internal(InternalReason::JournalUnavailable, Detail::new(&what)))
    }

    /// Every distinct branch name present in the durable journal, for deterministic
    /// `agent/<client>/<n>` allocation (REQ-001). Default returns empty.
    fn branch_names(&self) -> Result<Vec<String>, BusError> {
        Ok(Vec::new())
    }

    /// Looks up a previously committed `(branch, key)` row in `idempotency` (REQ-006..008).
    /// Default returns `Ok(None)`.
    fn lookup_idempotency(&self, _branch: &str, _key: &str) -> Result<Option<IdempotencyRecord>, BusError> {
        Ok(None)
    }

    /// Appends one entry and writes its `idempotency` row in the exact same database
    /// transaction (REQ-008). Default refuses cleanly with `validation/schema`.
    fn append_idempotent(&self, _req: AppendRequest, _idem: IdempotencyWrite) -> Result<EntryHash, AppendFailure> {
        Err(AppendFailure {
            error: BusError::Validation(
                ValidationReason::Schema,
                Detail::new("idempotency_key is not supported by this journal"),
            ),
            outcome: AppendOutcome::NotAppended,
        })
    }

    /// Reads and verifies the committed `events` array of command entry `hash` for
    /// idempotency replay (REQ-006, AC-7). Default returns `Ok(None)`.
    fn read_entry_events(&self, _hash: &Digest) -> Result<Option<Vec<CValue>>, BusError> {
        Ok(None)
    }

    /// Reads and verifies the committed `events` array of command entry `hash` on `branch`,
    /// failing closed if the verified header belongs to another branch (`CORE.BUS.ROUTE`
    /// REQ-006..008). Default delegates to [`RecordJournal::read_entry_events`].
    fn read_entry_events_on_branch(&self, _branch: &str, hash: &Digest) -> Result<Option<Vec<CValue>>, BusError> {
        self.read_entry_events(hash)
    }

    /// Streams every committed entry in append order with full header, link, and payload
    /// commitment verification (`CORE.BUS.PIPE.STAGE` [`Bus::rebuild_hooks`]). Default fails
    /// closed with `internal/journal_unavailable` so stub journals never appear empty.
    fn for_each_verified_entry(
        &self,
        _visit: &mut dyn FnMut(VerifiedEntry) -> Result<(), BusError>,
    ) -> Result<(), BusError> {
        Err(BusError::Internal(
            InternalReason::JournalUnavailable,
            Detail::new("this journal implementation does not support verified entry replay"),
        ))
    }
}

/// What a failed append left behind, decided where the journal error is still in hand (the
/// [`RecordJournal`] boundary).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppendOutcome {
    /// A refusal: nothing was appended. The bus stays usable.
    NotAppended,
    /// The entry may have landed (a failed or interrupted COMMIT, a chain that no longer
    /// verifies). The commit stage poisons the bus.
    Unknown,
}

/// A failed [`RecordJournal::append`]: the bus error for the caller and whether anything may
/// have been appended.
#[derive(Debug, Clone, PartialEq)]
pub struct AppendFailure {
    pub error: BusError,
    pub outcome: AppendOutcome,
}

impl AppendFailure {
    /// The failure of a journal append error: [`journal_error`] for the bus error, and
    /// [`append_outcome`] for the outcome.
    pub fn from_journal(e: &JournalError) -> AppendFailure {
        AppendFailure { error: journal_error(e), outcome: append_outcome(e) }
    }
}

/// Whether nothing was appended when `Journal::append` returned `e`. Only [`JournalError::AppendFailed`] (a
/// write or COMMIT that failed, including after the COMMIT, and every append of a journal
/// poisoned by one) and `chain_invalid` have an unknown outcome; every other error is a
/// refusal checked before anything is written.
pub fn append_outcome(e: &JournalError) -> AppendOutcome {
    match e {
        JournalError::AppendFailed(_) | JournalError::ChainInvalid(_) => AppendOutcome::Unknown,
        JournalError::HeadMoved { .. }
        | JournalError::InputLimit(_)
        | JournalError::Schema(_)
        | JournalError::MissingBlob(_)
        | JournalError::TimeRegressed { .. }
        | JournalError::TimeAhead { .. }
        | JournalError::EmptyStream(_)
        | JournalError::NotSaved(_)
        | JournalError::Newer(_)
        | JournalError::ReadOnly(_)
        | JournalError::NotOpened { .. } => AppendOutcome::NotAppended,
    }
}

/// The bus error of a journal error:
///
/// - `head_moved` is `conflict/head_moved`; `input_limit` is `validation/input_limit`; a
///   malformed draft (`schema`) is `internal/invariant_violated` (a bus bug);
/// - a clock refusal (`time_regressed`, `time_ahead`: the host clock stepped back behind the
///   chain tail, or is far ahead of it) is `precondition/false`, with the journal's detail.
///   The catalogue has no clock reason; adding one is CORE.BUS.PIPE.ERR's (a new catalogue
///   version);
/// - `read_only` (the store is not opened for writing or lost its project write lock) is
///   `precondition/project_locked`;
/// - every other storage or chain failure is `internal/journal_unavailable`.
pub fn journal_error(e: &JournalError) -> BusError {
    let d = Detail::new(&e.to_string());
    match e {
        JournalError::HeadMoved { .. } => BusError::Conflict(ConflictReason::HeadMoved, d),
        JournalError::InputLimit(_) => BusError::Validation(ValidationReason::InputLimit, d),
        JournalError::Schema(_) => BusError::Internal(InternalReason::InvariantViolated, d),
        JournalError::TimeRegressed { .. } | JournalError::TimeAhead { .. } => {
            BusError::Precondition(PreconditionReason::False, Detail::new(&format!("clock: {e}")))
        }
        JournalError::ReadOnly(_) => BusError::Precondition(PreconditionReason::ProjectLocked, d),
        JournalError::Newer(_) => BusError::Precondition(PreconditionReason::False, d),
        JournalError::AppendFailed(_)
        | JournalError::NotSaved(_)
        | JournalError::MissingBlob(_)
        | JournalError::ChainInvalid(_)
        | JournalError::EmptyStream(_)
        | JournalError::NotOpened { .. } => BusError::Internal(InternalReason::JournalUnavailable, d),
    }
}

impl RecordJournal for Journal {
    fn tail(&self) -> Result<Option<(u64, Digest)>, BusError> {
        Journal::tail(self).map(|t| t.map(|t| (t.seq, t.hash))).map_err(|e| journal_error(&e))
    }

    fn branch_head(&self, branch: &str) -> Result<Option<Digest>, BusError> {
        Journal::head(self, branch).map(|h| h.map(|h| h.hash)).map_err(|e| journal_error(&e))
    }

    fn append(&self, req: AppendRequest) -> Result<EntryHash, AppendFailure> {
        Journal::append(self, req).map_err(|e| AppendFailure::from_journal(&e))
    }

    fn branch_names(&self) -> Result<Vec<String>, BusError> {
        Journal::known_branch_names(self).map_err(|e| journal_error(&e))
    }

    fn lookup_idempotency(&self, branch: &str, key: &str) -> Result<Option<IdempotencyRecord>, BusError> {
        Journal::lookup_idempotency(self, branch, key).map_err(|e| journal_error(&e))
    }

    fn append_idempotent(&self, req: AppendRequest, idem: IdempotencyWrite) -> Result<EntryHash, AppendFailure> {
        Journal::append_idempotent(self, req, idem).map_err(|e| AppendFailure::from_journal(&e))
    }

    fn read_entry_events(&self, hash: &Digest) -> Result<Option<Vec<CValue>>, BusError> {
        Journal::read_entry_events(self, hash).map_err(|e| journal_error(&e))
    }

    fn first_on_branch(&self, branch: &str) -> Result<Option<Digest>, BusError> {
        Journal::first_on_branch(self, branch).map_err(|e| journal_error(&e))
    }

    fn read_entry_events_on_branch(&self, branch: &str, hash: &Digest) -> Result<Option<Vec<CValue>>, BusError> {
        Journal::read_entry_events_on_branch(self, branch, hash).map_err(|e| journal_error(&e))
    }

    fn for_each_verified_entry(
        &self,
        visit: &mut dyn FnMut(VerifiedEntry) -> Result<(), BusError>,
    ) -> Result<(), BusError> {
        match Journal::for_each_verified_entry(self, visit) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(bus_err)) => Err(bus_err),
            Err(j_err) => Err(journal_error(&j_err)),
        }
    }
}

/// The host inputs of a call: time, seed and request IDs (CONSTITUTION §4: recorded, never
/// drawn by the bus itself).
pub trait BusEnv: Send + Sync {
    /// The call's entry time. For a commit it is read under the commit lock, so entry times
    /// follow commit order.
    fn now(&self) -> EntryTime;
    /// The call's seed, recorded in its entry.
    fn seed(&self) -> u64;
    /// A fresh UUIDv7 request ID (recorded as an observed input of the filing).
    fn request_id(&self) -> Result<RequestId, BusError>;
}

/// The parts a [`Bus`] is built from.
pub struct BusParts {
    /// The command table of the Registry Manifest in force.
    pub table: Arc<CommandTable>,
    /// The handlers, each with its definition.
    pub handlers: HandlerSet,
    pub router: Arc<dyn Router>,
    pub journal: Arc<dyn RecordJournal>,
    /// The Activity Log router and writer (reads).
    pub streams: Streams,
    pub env: Arc<dyn BusEnv>,
    /// The Record Journal stream name (`record`).
    pub stream: String,
    /// The manifest digests every entry records.
    pub manifests: Manifests,
}

// ------------------------------------------------------------------ the bus

/// Identity-shared synchronization primitives across [`Bus`] and every spawned background job.
pub(crate) struct BusSync {
    pub(crate) branch_locks: BranchLocks,
    pub(crate) commit_lock: Mutex<()>,
    pub(crate) poisoned: AtomicBool,
}

/// Cloneable `'static + Send + Sync` handle to a [`Bus`]'s configuration and shared
/// synchronization primitives so `&self` calls can submit long-running jobs without adding
/// any lock on the synchronous R0 fast path.
#[derive(Clone)]
pub(crate) struct BusHandle {
    pub(crate) table: Arc<CommandTable>,
    pub(crate) handlers: Arc<HandlerSet>,
    pub(crate) router: Arc<dyn Router>,
    pub(crate) journal: Arc<dyn RecordJournal>,
    pub(crate) streams: Streams,
    pub(crate) env: Arc<dyn BusEnv>,
    pub(crate) stream: Arc<str>,
    pub(crate) manifests: Manifests,
    pub(crate) hooks: Arc<Hooks>,
    pub(crate) branches: Option<Arc<dyn BranchState>>,
    pub(crate) outputs: Option<Arc<dyn OutputSource>>,
    pub(crate) reasons: Arc<BTreeMap<String, String>>,
    pub(crate) session: Option<Arc<dyn SessionStart>>,
    pub(crate) replay: Option<Arc<BTreeMap<String, String>>>,
    pub(crate) probe: Arc<dyn StageProbe>,
    pub(crate) egress: Option<Arc<EgressConfig>>,
    pub(crate) handshake_hosts: Option<Arc<dyn HandshakeHostsSource>>,
    pub(crate) sync: Arc<BusSync>,
}

/// See [`Bus::set_decision_state`].
pub trait DecisionState: Send + Sync {
    fn view(&self) -> Result<Box<dyn StateView>, BusError>;
}

/// The requests of the project, for `request.approve_request@1`.
pub trait RequestSource: Send + Sync {
    /// Every request, on whichever branch it was filed.
    fn book(&self) -> Result<RequestBook, BusError>;
    /// The parameters that a request was filed with, as they were typed.
    fn asked(&self, request: &RequestId) -> Result<Option<CValue>, BusError>;
    /// Why `command` cannot run as the approval of a request in this program, if it cannot.
    fn refused(&self, _command: &CommandId) -> Option<String> {
        None
    }
}

/// The result of `request.approve_request@1`: what the command gave, with its name, which the entry says.
fn with_its_command(ran: CommandResult) -> CommandResult {
    let CommandResult::Done { result, events, entry, activity } = ran else { return ran };
    let command = events.iter().find(|e| e.type_id().as_str() == REQUEST_APPROVED).and_then(|e| match e.body() {
        CValue::Obj(o) => o.get("command").cloned(),
        _ => None,
    });
    let result = CValue::Obj(BTreeMap::from([
        ("command".to_string(), command.unwrap_or(CValue::Null)),
        ("result".to_string(), result.unwrap_or(CValue::Null)),
    ]));
    CommandResult::Done { result: Some(result), events, entry, activity }
}

/// The command bus of one open project.
pub struct Bus {
    pub(crate) handle: BusHandle,
    long_running: BTreeSet<CommandId>,
    /// See [`Bus::check_before_filing`].
    checked_before_filing: BTreeSet<CommandId>,
    /// See [`Bus::no_requests_for`].
    without_handler: BTreeSet<CommandId>,
    decision_state: Option<Arc<dyn DecisionState>>,
    requests: Option<Arc<dyn RequestSource>>,
    scheduler: Option<Arc<dyn JobScheduler>>,
    snapshot_provider: Option<Arc<dyn StateSnapshotProvider>>,
    /// The calls come from entries (D-107), so a path is what the project has kept of it.
    recorded: bool,
}

impl fmt::Debug for Bus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bus")
            .field("handlers", &self.handle.handlers)
            .field("stream", &self.handle.stream)
            .field("hooks", &self.handle.hooks.list.len())
            .field("poisoned", &self.handle.sync.poisoned.load(Ordering::SeqCst))
            .field("long_running", &self.long_running.len())
            .finish_non_exhaustive()
    }
}

pub(crate) fn invariant(detail: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(detail))
}

/// Project handlers name their immutable content in the signed event body.
/// Attach it to the same journal append so copy and garbage collection see
/// the references. Only the top-level list of a project operation, or of the record of an import
/// (the event of `import.<format>@1`), is trusted.
pub fn project_blob_refs(events: &[Event]) -> Result<Vec<Digest>, BusError> {
    let mut addresses = BTreeSet::new();
    let names_blobs = |kind: &str| kind == "ProjectOperation" || kind.starts_with("import.");
    for e in events.iter().filter(|e| names_blobs(e.type_id().as_str())) {
        let CValue::Obj(fields) = e.body() else { continue };
        let Some(value) = fields.get("blob_refs") else { continue };
        let CValue::Arr(list) = value else { return Err(invariant("malformed blob reference list")) };
        for item in list {
            let CValue::Str(s) = item else { return Err(invariant("non-string blob reference")) };
            let d = TypesDigest::parse(s).map_err(|_| invariant("invalid blob digest"))?;
            addresses.insert(d.to_bytes());
        }
    }
    Ok(addresses.into_iter().map(Digest).collect())
}

/// Whether `class` is a read (R0, R1): never committed to the Record Journal (D-031).
pub(crate) fn is_read(class: SideEffect) -> bool {
    match class {
        SideEffect::R0 | SideEffect::R1 => true,
        SideEffect::W1
        | SideEffect::W2
        | SideEffect::W3
        | SideEffect::X1
        | SideEffect::I1
        | SideEffect::D1
        | SideEffect::M1
        | SideEffect::S1
        | SideEffect::A0 => false,
    }
}

/// The placeholder time of a commit's draft (and a filing's): the commit stage replaces it
/// with [`BusEnv::now`] under its commit lock, so no time is read before the lock.
pub(crate) fn unset_time() -> EntryTime {
    EntryTime { utc: String::new(), mono_ns: 0, sync: String::new() }
}

/// Where a channel's principal sits, for the Activity Log router.
fn locality(kind: ChannelKind) -> Locality {
    match kind {
        ChannelKind::ServerMcp | ChannelKind::ServerSession | ChannelKind::ServerService => Locality::External,
        ChannelKind::Gui
        | ChannelKind::Cli
        | ChannelKind::Python
        | ChannelKind::Control
        | ChannelKind::Mcp
        | ChannelKind::Service
        | ChannelKind::Device
        | ChannelKind::Internal => Locality::Local,
    }
}

/// The command whose entry begins the branch of a program run, and the event in it that names who started it.
const START_RUN: &str = "program.run@1";
const RUN_STARTED: &str = "RunStarted";
/// What the host writes down of a program run or a batch while it carries it out. No agent sees these commands,
/// and one that starts a run needs them written all the same.
pub(crate) const RUN_RECORDS: [&str; 3] =
    ["project.finalise_run@1", "project.record_batch_run@1", "project.record_run_inputs@1"];

/// D-072: the branch of a program run is the agent's own if that agent started the run. The first entry of the
/// branch says who did, and no parameter does. While there is none, only the start of the run can be written.
fn check_own_run(
    principal: &Principal,
    name: &BranchName,
    command: &str,
    journal: &dyn RecordJournal,
) -> Result<(), BusError> {
    let refuse = |what: &str| {
        Err(BusError::Policy(PolicyReason::AgentWriteForbidden, Detail::new(&format!("branch {name}: {what}"))))
    };
    let Some(first) = journal.first_on_branch(name.as_str())? else {
        return if command == START_RUN { Ok(()) } else { refuse("no run has started on it") };
    };
    let events = journal.read_entry_events_on_branch(name.as_str(), &first)?.unwrap_or_default();
    let member = |v: &CValue, key: &str| if let CValue::Obj(o) = v { o.get(key).cloned() } else { None };
    let started = events.iter().find(|e| member(e, "type") == Some(CValue::Str(RUN_STARTED.to_owned())));
    let by = started.and_then(|e| member(&member(&member(e, "body")?, "record")?, "principal"));
    if by == Some(principal.reference().to_value()) {
        Ok(())
    } else {
        refuse("another one started the run")
    }
}

/// The bus's own branch check, independent of the [`Router`]: an `agent` principal commits and
/// files requests only on a branch it owns as an agent ([`Owner::Agent`], the `agent/`
/// namespace; CONSTITUTION §3), OR on a non-agent branch when `route.coedited` is set AND
/// authoritative [`BranchState`] independently confirms a recorded co-editing opt-in for
/// that branch and agent session (REQ-002), OR on the branch of a run that it started ([`check_own_run`]).
fn check_agent_branch(
    principal: &Principal,
    route: &RouteTarget,
    channel: &dyn Channel,
    branches: Option<&dyn BranchState>,
    (command, journal): (&str, &dyn RecordJournal),
) -> Result<(), BusError> {
    let sid = if principal.kind() == PrincipalKind::Agent && route.branch.owner() != Owner::Agent && route.coedited {
        branch_session_id(channel.session()).ok()
    } else {
        None
    };
    check_agent_branch_with_sid(principal, route, sid.as_ref(), branches, (command, journal))
}

/// Owned-session variant of [`check_agent_branch`] so deferred background job commits re-verify
/// co-editing opt-ins under both the re-acquired branch ticket and the commit lock without
/// borrowing `Call::channel`.
pub(crate) fn check_agent_branch_with_sid(
    principal: &Principal,
    route: &RouteTarget,
    agent_sid: Option<&JournalSessionId>,
    branches: Option<&dyn BranchState>,
    (command, journal): (&str, &dyn RecordJournal),
) -> Result<(), BusError> {
    let name = &route.branch;
    if principal.kind() == PrincipalKind::Agent {
        if route.promotion {
            // The commit stage lets no other entry through this way.
            if name.owner() == Owner::Agent || route.coedited || route.create_agent_branch.is_some() {
                return Err(invariant("a promotion is routed to a branch that takes none"));
            }
        } else if name.is_run() && route.create_agent_branch.is_none() {
            return check_own_run(principal, name, command, journal);
        } else if name.owner() != Owner::Agent {
            if !route.coedited {
                return Err(BusError::Policy(
                    PolicyReason::AgentWriteForbidden,
                    Detail::new(&format!(
                        "an agent writes only to an {AGENT_PREFIX} branch unless co-editing is allowed there; \
                         the call was routed to {name}"
                    )),
                ));
            }
            if route.create_agent_branch.is_some() {
                return Err(invariant("cannot lazily create an agent branch on a non-agent branch"));
            }
            let Some(state) = branches else {
                return Err(BusError::Policy(
                    PolicyReason::AgentWriteForbidden,
                    Detail::new("co-editing opt-in cannot be verified without authoritative branch state"),
                ));
            };
            let Some(sid) = agent_sid else {
                return Err(BusError::Policy(
                    PolicyReason::AgentWriteForbidden,
                    Detail::new("agent session has no valid co-editing session identifier"),
                ));
            };
            let table = state.branches()?;
            let opted_in = table.coediting(name.as_str()).is_some_and(|set| set.contains(sid));
            if !opted_in {
                return Err(BusError::Policy(
                    PolicyReason::AgentWriteForbidden,
                    Detail::new(&format!(
                        "no recorded co-editing opt-in on branch {name} for agent session {}",
                        sid.as_str()
                    )),
                ));
            }
        } else {
            if route.coedited {
                return Err(invariant("agent_coedited cannot be set on an agent branch"));
            }
            if let Some((ref client, n)) = route.create_agent_branch {
                if n == 0 || name.as_str() != format!("{AGENT_PREFIX}{client}/{n}") {
                    return Err(invariant("create_agent_branch does not match routed agent branch name"));
                }
            }
        }
    } else if route.coedited || route.promotion || route.create_agent_branch.is_some() {
        return Err(invariant("non-agent principal cannot carry agent routing flags"));
    }
    Ok(())
}

/// A read (R0, R1) has no branch head to guard and no entry: an envelope field that only a
/// commit can honour is refused rather than ignored.
fn read_envelope(inv: &Invocation) -> Result<(), BusError> {
    let field = if inv.expected_head.is_some() {
        "expected_head"
    } else if inv.idempotency_key.is_some() {
        "idempotency_key"
    } else if !inv.consumed_r1.is_empty() {
        "consumed_r1"
    } else {
        return Ok(());
    };
    Err(BusError::Validation(
        ValidationReason::Schema,
        Detail::new(&format!("{field} applies to commits only; {} is a read", inv.command)),
    ))
}

fn ai_assistance(kind: PrincipalKind) -> AiAssistance {
    match kind {
        PrincipalKind::Agent => AiAssistance::Executed,
        PrincipalKind::Human
        | PrincipalKind::Script
        | PrincipalKind::Service
        | PrincipalKind::Device
        | PrincipalKind::System => AiAssistance::None,
    }
}

/// Execution path for idempotency domain separation (`CORE.BUS.ROUTE` REQ-006..007):
/// direct execution, approval execution (`approval_of`), and pending request filing
/// (`request.file_request@1`) occupy disjoint `args_digest` domains on the same branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IdempotencyKind<'a> {
    Run,
    RunApproved { request: RequestId, command_name: &'a str, command_major: u32, params_commitment: TypesDigest },
    File { command_name: &'a str, command_major: u32, params_commitment: TypesDigest },
}

/// Owned equivalent of [`IdempotencyKind`] moved into a long-running job's commit closure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum IdempotencyKindOwned {
    Run,
    RunApproved { request: RequestId, command_name: String, command_major: u32, params_commitment: TypesDigest },
}

impl IdempotencyKindOwned {
    pub(crate) fn from_borrowed(kind: IdempotencyKind<'_>) -> Result<Self, BusError> {
        match kind {
            IdempotencyKind::Run => Ok(IdempotencyKindOwned::Run),
            IdempotencyKind::RunApproved { request, command_name, command_major, params_commitment } => {
                Ok(IdempotencyKindOwned::RunApproved {
                    request,
                    command_name: command_name.to_string(),
                    command_major,
                    params_commitment,
                })
            }
            IdempotencyKind::File { .. } => Err(invariant("pending request filings never run as background jobs")),
        }
    }

    pub(crate) fn as_borrowed(&self) -> IdempotencyKind<'_> {
        match self {
            IdempotencyKindOwned::Run => IdempotencyKind::Run,
            IdempotencyKindOwned::RunApproved { request, command_name, command_major, params_commitment } => {
                IdempotencyKind::RunApproved {
                    request: *request,
                    command_name: command_name.as_str(),
                    command_major: *command_major,
                    params_commitment: *params_commitment,
                }
            }
        }
    }
}

/// Computes the canonical RFC 8785 `args_digest` for a pending request filing, matching the
/// actual committed `request.file_request@1` command and `{"command", "params"}` arguments
/// written by [`Filing::commit`].
fn filing_args_digest(command: &CommandId, entry_params: &CValue) -> Result<Digest, BusError> {
    let file_cmd = CommandId::parse(&format!("{FILE_REQUEST}@1"))
        .map_err(|e| invariant(&format!("file_request command id: {e}")))?;
    let mut params = BTreeMap::new();
    params.insert("command".to_string(), CValue::Str(command.as_str().to_string()));
    params.insert("params".to_string(), entry_params.clone());
    args_digest(&file_cmd, &CValue::Obj(params))
}

/// Computes the canonical RFC 8785 `args_digest` for an approval execution (`approval_of: Some`),
/// domain-separated from both non-approval `Bus::run` (2-key object) and different `approval_of`
/// UUIDs.
fn approval_args_digest(
    command: &CommandId,
    entry_params: &CValue,
    approval_of: RequestId,
) -> Result<Digest, BusError> {
    let mut o = BTreeMap::new();
    o.insert("approval_of".to_string(), CValue::Str(approval_of.to_string()));
    o.insert("command".to_string(), CValue::Str(command.as_str().to_string()));
    o.insert("params".to_string(), entry_params.clone());
    canon_digest(&CValue::Obj(o)).map_err(|e| {
        BusError::Validation(ValidationReason::Schema, Detail::new(&format!("idempotency approval args_digest: {e}")))
    })
}

/// RAII guard for a tentative `agent/<client>/<n>` reservation acquired during [`Router::route`]
/// or [`Router::route_request`]. Dropping without [`Self::confirm`] releases the tentative
/// reservation (covering `dry_run`, pre-commit errors, `AppendOutcome::NotAppended`, and unwinds).
struct TentativeReservationGuard<'r, 'c> {
    router: &'r dyn Router,
    channel: &'c dyn Channel,
    branch: Option<BranchName>,
}

impl<'r, 'c> TentativeReservationGuard<'r, 'c> {
    fn new(router: &'r dyn Router, channel: &'c dyn Channel, route: &RouteTarget) -> Self {
        let branch = route.create_agent_branch.as_ref().map(|_| route.branch.clone());
        TentativeReservationGuard { router, channel, branch }
    }

    fn confirm(&mut self) {
        if let Some(branch) = self.branch.take() {
            self.router.confirm_agent_branch(self.channel, &branch);
        }
    }

    fn into_owned(mut self, router: Arc<dyn Router>, session: SessionHandle) -> OwnedReservationGuard {
        let branch = self.branch.take();
        OwnedReservationGuard::new(router, session, branch)
    }
}

impl Drop for TentativeReservationGuard<'_, '_> {
    fn drop(&mut self) {
        if let Some(branch) = self.branch.take() {
            self.router.release_tentative_branch(self.channel, &branch);
        }
    }
}

/// Information required to lazily create `agent/<client>/<n>` on its first commit.
pub(crate) struct PendingAgentCreate {
    pub(crate) client: String,
    pub(crate) number: u64,
    pub(crate) fork_from_branch: BranchName,
    pub(crate) fork_from: Digest,
}

/// The routed branch, the head the call is decided against, co-editing and lazy-branch flags,
/// optional idempotency key + `args_digest`, tentative agent-branch reservation guard, and the
/// branch's writer ticket, held until the target is dropped at the end of the call
/// (CORE.BUS.ROUTE REQ-005).
struct Target<'r, 'c> {
    route: RouteTarget,
    branch: String,
    head: Digest,
    coedited: bool,
    create_agent_branch: Option<PendingAgentCreate>,
    idempotency: Option<(String, Digest)>,
    reservation: TentativeReservationGuard<'r, 'c>,
    ticket: BranchTicket,
}

/// Owned equivalent of [`Target`] held inside a long-running job's deferred commit phase.
pub(crate) struct TargetOwned {
    pub(crate) route: RouteTarget,
    pub(crate) branch: String,
    pub(crate) head: Digest,
    pub(crate) coedited: bool,
    pub(crate) create_agent_branch: Option<PendingAgentCreate>,
    pub(crate) idempotency: Option<(String, Digest)>,
    pub(crate) reservation: OwnedReservationGuard,
    pub(crate) _ticket: BranchTicket,
}

/// What the idempotency key of a call says.
enum Known {
    /// Nothing yet: the key to record, if there is one.
    New(Option<(String, Digest)>),
    /// The call was committed before.
    Replay { entry: EntryHash, result: Option<CValue>, events: Vec<Event> },
}

/// Result of the route guard: proceed to handler/commit under `Target`, or short-circuit with
/// a verified idempotency replay.
enum GuardOutcome<'r, 'c> {
    Proceed(Box<Target<'r, 'c>>),
    Replay { entry: EntryHash, result: Option<CValue>, events: Vec<Event> },
}

/// One built entry, ready to append.
struct Built {
    draft: EntryDraft,
    entry: Entry,
}

/// Extracts and cross-checks the filed `RequestId` from a replayed filing's committed
/// `RequestFiled` event (`body.request`, matching [`Filing::commit`]'s `filed_body`), requiring
/// exactly one `RequestFiled` event and strictly validating any present `result_json` as
/// `{"request_id": "<matching uuid>"}` while permitting `result: None` (`result_json = NULL`).
fn extract_filed_request_id(result: Option<&CValue>, events: &[Event]) -> Result<RequestId, BusError> {
    let mut event_id: Option<RequestId> = None;
    for ev in events {
        if ev.type_id().as_str() == REQUEST_FILED {
            let CValue::Obj(o) = ev.body() else {
                return Err(invariant("replayed RequestFiled event body is not an object"));
            };
            let Some(CValue::Str(s)) = o.get("request") else {
                return Err(invariant("replayed RequestFiled event lacks string \"request\" field"));
            };
            let parsed = RequestId::parse(s)
                .map_err(|_| invariant("replayed RequestFiled event \"request\" is not a valid request_id"))?;
            if event_id.replace(parsed).is_some() {
                return Err(invariant("replayed filing entry contains multiple RequestFiled events"));
            }
        }
    }
    let id = event_id.ok_or_else(|| invariant("replayed filing record lacks a RequestFiled event"))?;
    if let Some(val) = result {
        let CValue::Obj(o) = val else {
            return Err(invariant("replayed filing result_json must be an object"));
        };
        if o.len() != 1 {
            return Err(invariant("replayed filing result_json must contain only \"request_id\""));
        }
        let Some(CValue::Str(s)) = o.get("request_id") else {
            return Err(invariant("replayed filing result_json lacks string \"request_id\" field"));
        };
        let res_id = RequestId::parse(s)
            .map_err(|_| invariant("replayed filing result_json \"request_id\" is not a valid request_id"))?;
        if res_id != id {
            return Err(invariant("replayed filing result_json request_id differs from RequestFiled event"));
        }
    }
    Ok(id)
}

/// Verifies that a replayed `RequestFiled` or `RequestApproved` event body binds the expected
/// command `(name, major)` and `params_commitment` (defence against mutable-table
/// `idempotency.args_digest` tampering on the same branch).
fn check_request_event_binding(
    body: &BTreeMap<String, CValue>,
    event_name: &str,
    command_name: &str,
    command_major: u32,
    params_commitment: TypesDigest,
) -> Result<(), BusError> {
    let Some(CValue::Str(ev_cmd)) = body.get("command") else {
        return Err(invariant(&format!("replayed {event_name} event lacks string \"command\" field")));
    };
    let Ok(parsed_cmd) = CommandId::parse(ev_cmd) else {
        return Err(invariant(&format!("replayed {event_name} event \"command\" is not a valid command id")));
    };
    if parsed_cmd.name() != command_name || parsed_cmd.major() != command_major {
        return Err(invariant(&format!("replayed {event_name} event command differs from invocation")));
    }
    let Some(CValue::Str(ev_pc)) = body.get("params_commitment") else {
        return Err(invariant(&format!("replayed {event_name} event lacks string \"params_commitment\" field")));
    };
    if ev_pc.as_str() != params_commitment.as_str() {
        return Err(invariant(&format!("replayed {event_name} event params_commitment differs from invocation")));
    }
    Ok(())
}

/// Enforces replay kind consistency between the replayed committed entry's events and the
/// current execution path (`Run`, `RunApproved`, or `File`) on both `dry_run: true` and
/// `dry_run: false`.
fn validate_replay_kind(kind: IdempotencyKind<'_>, result: Option<&CValue>, events: &[Event]) -> Result<(), BusError> {
    let has_filed = events.iter().any(|ev| ev.type_id().as_str() == REQUEST_FILED);
    let has_approved = events.iter().any(|ev| ev.type_id().as_str() == REQUEST_APPROVED);
    match kind {
        IdempotencyKind::File { command_name, command_major, params_commitment } => {
            if has_approved {
                return Err(invariant("replayed File record contains RequestApproved event"));
            }
            let _ = extract_filed_request_id(result, events)?;
            let Some(CValue::Obj(o)) = events.iter().find(|ev| ev.type_id().as_str() == REQUEST_FILED).map(Event::body)
            else {
                return Err(invariant("replayed filing record lacks a RequestFiled object body"));
            };
            check_request_event_binding(o, REQUEST_FILED, command_name, command_major, params_commitment)?;
            Ok(())
        }
        IdempotencyKind::Run => {
            if has_filed || has_approved {
                return Err(invariant("replayed Run record contains request filing/approval events"));
            }
            Ok(())
        }
        IdempotencyKind::RunApproved { request: expected_req, command_name, command_major, params_commitment } => {
            if has_filed {
                return Err(invariant("replayed RunApproved record carries RequestFiled"));
            }
            let mut approved: Option<(RequestId, &BTreeMap<String, CValue>)> = None;
            for ev in events {
                if ev.type_id().as_str() == REQUEST_APPROVED {
                    let CValue::Obj(o) = ev.body() else {
                        return Err(invariant("replayed RequestApproved event body is not an object"));
                    };
                    let Some(CValue::Str(s)) = o.get("request") else {
                        return Err(invariant("replayed RequestApproved event lacks string \"request\" field"));
                    };
                    let parsed = RequestId::parse(s).map_err(|_| {
                        invariant("replayed RequestApproved event \"request\" is not a valid request_id")
                    })?;
                    if approved.replace((parsed, o)).is_some() {
                        return Err(invariant("replayed approval entry contains multiple RequestApproved events"));
                    }
                }
            }
            let Some((approved_req, o)) = approved else {
                return Err(invariant("replayed RunApproved record lacks a RequestApproved event"));
            };
            if approved_req != expected_req {
                return Err(invariant("replayed RunApproved RequestApproved.request differs from approval_of"));
            }
            check_request_event_binding(o, REQUEST_APPROVED, command_name, command_major, params_commitment)?;
            Ok(())
        }
    }
}

impl BusHandle {
    pub(crate) fn is_poisoned(&self) -> bool {
        self.sync.poisoned.load(Ordering::SeqCst) || self.sync.commit_lock.is_poisoned()
    }

    pub(crate) fn poison(&self) {
        self.sync.poisoned.store(true, Ordering::SeqCst);
    }

    /// `internal/invariant_violated` on a poisoned bus. Checked before every commit, and
    /// before a commit-class dry run and a filing's request ID, so a poisoned bus does not
    /// report what a commit would do.
    pub(crate) fn refuse_if_poisoned(&self) -> Result<(), BusError> {
        if self.is_poisoned() {
            return Err(invariant("the bus is poisoned by an earlier failure after its precommit; reopen the project"));
        }
        Ok(())
    }

    /// Resolves the current head of `branch`: first from durable entries in the journal, then
    /// from authoritative [`BranchState`] (for a freshly created empty branch whose head is its
    /// `created_from` digest), falling back to [`GENESIS_PREV`].
    pub(crate) fn resolve_branch_head(&self, branch: &str) -> Result<Digest, BusError> {
        if let Some(h) = self.journal.branch_head(branch)? {
            return Ok(h);
        }
        if let Some(ref state) = self.branches {
            let table = state.branches()?;
            if let Some(h) = table.head(branch) {
                return Ok(Digest(h.to_bytes()));
            }
        }
        Ok(GENESIS_PREV)
    }

    /// The head at which a new branch leaves `source`: that of the branch table, for the newest entry can be
    /// the header of a session, which is no state that work starts from (D-077). Without a table it is that
    /// entry.
    pub(crate) fn fork_head(&self, source: &str) -> Result<Digest, BusError> {
        let table = self.branches.as_ref().map(|state| state.branches()).transpose()?;
        match table.as_ref().and_then(|table| table.head(source)) {
            Some(head) => Ok(Digest(head.to_bytes())),
            None => self.resolve_branch_head(source),
        }
    }

    /// Checks `(branch, key)` against the idempotency table: mismatched arguments fail with
    /// `idempotency_mismatch/args_digest_differs`, matching arguments decode and verify the
    /// stored result, branch binding, committed entry events, and replay kind consistency, and
    /// absent keys proceed.
    pub(crate) fn check_idempotency(
        &self,
        branch: &str,
        key: &str,
        req_args_digest: Digest,
        idem_kind: IdempotencyKind<'_>,
    ) -> Result<IdempotencyDecision, BusError> {
        let Some(rec) = self.journal.lookup_idempotency(branch, key)? else {
            return Ok(IdempotencyDecision::Proceed);
        };
        if rec.branch != branch {
            return Err(invariant("stored idempotency row belongs to another branch"));
        }
        if rec.args_digest != req_args_digest {
            return Err(BusError::IdempotencyMismatch(
                IdempotencyMismatchReason::ArgsDigestDiffers,
                Detail::new(&format!(
                    "idempotency key {key:?} on branch {branch} was already committed with different arguments"
                )),
            ));
        }
        let result = match &rec.result_json {
            Some(bytes) => {
                if bytes.len() > MAX_IDEMPOTENCY_RESULT_BYTES || digest_bytes(bytes) != rec.result_digest {
                    return Err(invariant("stored idempotency result_json does not match result_digest"));
                }
                let val = parse_with_limits(bytes, MAX_IDEMPOTENCY_RESULT_BYTES, MAX_DEPTH)
                    .map_err(|_| invariant("stored idempotency result_json is not valid JSON"))?;
                if to_canonical_bytes(&val).ok().as_deref() != Some(bytes.as_slice()) {
                    return Err(invariant("stored idempotency result_json is not canonical RFC 8785"));
                }
                Some(val)
            }
            None => {
                if rec.result_digest != idempotency_no_result_digest() {
                    return Err(invariant("stored idempotency row is missing result_json for non-empty result_digest"));
                }
                None
            }
        };
        let raw_events = self
            .journal
            .read_entry_events_on_branch(branch, &rec.entry_hash)?
            .ok_or_else(|| invariant("idempotency row references an entry missing from the journal"))?;
        let events = raw_events
            .into_iter()
            .map(|v| Event::from_value(v).map_err(|e| invariant(&format!("stored event envelope: {e}"))))
            .collect::<Result<Vec<_>, BusError>>()?;
        validate_replay_kind(idem_kind, result.as_ref(), &events)?;
        Ok(IdempotencyDecision::Replay { entry: rec.entry_hash, result, events })
    }

    /// Plans the `BranchCreated` event for a lazily created `agent/<client>/<n>` branch
    /// through [`fid_journal::branch::plan_agent_branch`].
    pub(crate) fn plan_lazy_branch_event(&self, create: &PendingAgentCreate) -> Result<Event, BusError> {
        let fork_from = TypesDigest::from_bytes(create.fork_from.0);
        let branches = match &self.branches {
            Some(state) => state.branches()?,
            None => Branches::genesis(fork_from),
        };
        let is_head = |d: &TypesDigest| *d == fork_from || branches.knows_head(d);
        let ev = plan_agent_branch(&branches, &create.client, create.number, fork_from, &is_head)
            .map_err(|e| branch_error_to_bus(&e))?;
        Ok(Event::new(EventType::new(ev.type_id())?, ev.body()))
    }

    /// REQ-006: the call record of a read goes to the Activity Log writer only.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn hand_off_read_owned(
        &self,
        branch: &str,
        loc: Locality,
        inv: &Invocation,
        principal: &Principal,
        def: &CommandDef,
        validated: &Validated,
        seed: u64,
        events: Vec<Event>,
        sources: &[EventSource],
        result: Option<CValue>,
    ) -> Result<CommandResult, BusError> {
        let draft = self.command_draft(
            principal,
            def,
            validated,
            &events,
            sources,
            branch,
            ACTIVITY_STREAM,
            seed,
            Vec::new(),
            inv,
            self.env.now(),
        )?;
        let outcome = self
            .streams
            .complete_call(loc, inv.program_step.as_ref(), &draft)
            .map_err(|e| invariant(&format!("call record refused by the stream router: {e}")))?;
        Ok(CommandResult::Done { result, events, entry: None, activity: Some(outcome) })
    }

    /// The command entry draft of a call (module docs, "Entry contents"), at `time`. For a
    /// commit, `time` is [`unset_time`]: the commit stage sets the logical parent and, under
    /// its lock, the time.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn command_draft(
        &self,
        principal: &Principal,
        def: &CommandDef,
        validated: &Validated,
        events: &[Event],
        sources: &[EventSource],
        branch: &str,
        stream: &str,
        seed: u64,
        consumed_r1: Vec<Digest>,
        inv: &Invocation,
        time: EntryTime,
    ) -> Result<EntryDraft, BusError> {
        let args = validated.entry_params().clone();
        let reason = match self.reasons.get(inv.command.as_str()) {
            None => None,
            Some(field) => match &args {
                CValue::Obj(o) => match o.get(field) {
                    None => None,
                    Some(CValue::Str(s)) => Some(s.clone()),
                    Some(_) => {
                        return Err(BusError::Validation(
                            ValidationReason::Schema,
                            Detail::new(&format!("reason parameter {field} is not a string")),
                        ))
                    }
                },
                _ => None,
            },
        };
        Ok(EntryDraft {
            stream: stream.to_string(),
            branch: branch.to_string(),
            logical_parent: None,
            time,
            principal: principal.to_draft(),
            ai_assistance: ai_assistance(principal.kind()),
            manifests: self.manifests,
            reason,
            human_assertion: None,
            agent_coedited: false,
            promoted: None,
            body: DraftBody::Command(CommandDraft {
                id: def.id.clone(),
                major: def.major,
                class: def.side_effect,
                determinism: def.determinism,
                seed,
                args,
                events: events.iter().map(Event::to_value).collect(),
                inputs: Vec::new(),
                consumed_r1,
                outputs: Vec::new(),
                algorithms: validated.algorithms(),
                event_sources: sources.to_vec(),
                replay: None,
            }),
        })
    }

    /// The replay record of a call for its entry, `None` on a bus that records none. Its context also says on which
    /// channel the call came ([`CHANNEL_CONTEXT`]).
    pub(crate) fn replay_record(
        &self,
        record: &CallRecord,
        channel: ChannelKind,
    ) -> Result<Option<Box<ReplayRecord>>, BusError> {
        let Some(context) = &self.replay else { return Ok(None) };
        let mut made = record.snapshot(context)?;
        made.context.insert(CHANNEL_CONTEXT.to_string(), channel.as_str().to_string());
        Ok(Some(Box::new(made)))
    }

    /// The record a hook sees of `built`, a command entry, a session header or a move of the head.
    fn record<'b>(&self, built: &'b Built, decided_at: Digest) -> Result<CommitRecord<'b>, BusError> {
        let d = &built.draft;
        let c = match &d.body {
            DraftBody::Command(c) => c,
            DraftBody::HeadMove(_) | DraftBody::SessionHeader(_) => {
                return Ok(CommitRecord {
                    origin: None,
                    journal: None,
                    decided_at,
                    header: &built.entry.header,
                    payload: &built.entry.payload,
                    args: None,
                })
            }
            _ => return Err(invariant(&format!("the commit stage commits no {} entries", d.kind()))),
        };
        Ok(CommitRecord {
            origin: Some(EntryOrigin::from_draft(d)?),
            journal: Some(JournalOrigin {
                kind: d.principal.kind,
                command: c.id.clone(),
                major: c.major,
                class: c.class,
                branch: d.branch.clone(),
                source: EventSource::Handler,
                human_assertion: built.entry.header.human_assertion.clone(),
            }),
            decided_at,
            header: &built.entry.header,
            payload: &built.entry.payload,
            args: Some(&c.args),
        })
    }

    /// Shared commit stage (steps 1 to 5) used by both synchronous commits and deferred
    /// long-running job commits, including W3 release protection of `main` evaluated strictly
    /// under `commit_lock`.
    #[allow(clippy::too_many_arguments)]
    fn commit_common(
        &self,
        reserved: Option<&RecordedSalts>,
        Deed { cancel, acted, landed }: Deed<'_>,
        route: &RouteTarget,
        branch: &str,
        expected_head: Digest,
        coedited: bool,
        create_agent_branch: Option<&PendingAgentCreate>,
        idempotency: Option<&(String, Digest)>,
        principal: &Principal,
        agent_sid: Option<&JournalSessionId>,
        mut draft: EntryDraft,
        events: &mut Vec<Event>,
        result: Option<&CValue>,
        confirm_reservation: &mut dyn FnMut(),
    ) -> Result<EntryHash, BusError> {
        let Ok(_lock) = self.sync.commit_lock.lock() else {
            // A panic while the lock was held (a hook, the journal): the folded state may no
            // longer match the journal.
            self.poison();
            return Err(invariant(
                "an earlier commit panicked while holding the commit lock; the bus is poisoned; reopen the project",
            ));
        };
        self.refuse_if_poisoned()?;
        // Re-verify agent branch / co-editing authorisation under the bus-wide commit lock
        // against authoritative `self.branches` so a concurrent revocation committed on another
        // branch while this call ran its handler cannot be bypassed (REQ-002).
        let writes = match &draft.body {
            DraftBody::Command(c) => format!("{}@{}", c.id, c.major),
            _ => String::new(),
        };
        check_agent_branch_with_sid(
            principal,
            route,
            agent_sid,
            self.branches.as_deref(),
            (&writes, self.journal.as_ref()),
        )?;
        // 1. tail, then branch head (or fork head), then the entry time.
        let (tail_seq, tail_hash) = self.journal.tail()?.unwrap_or((0, GENESIS_PREV));
        let decided_at = match create_agent_branch {
            Some(create) => {
                if let Some(existing) = self.journal.branch_head(branch)? {
                    return Err(BusError::Conflict(
                        ConflictReason::HeadMoved,
                        Detail::new(&format!("branch {branch} already has entry {existing} before lazy creation")),
                    ));
                }
                let fork_now = self.fork_head(create.fork_from_branch.as_str())?;
                // A deed is recorded all the same, on a branch that leaves its source where it was.
                if fork_now != create.fork_from && !acted {
                    return Err(BusError::Conflict(
                        ConflictReason::HeadMoved,
                        Detail::new(&format!(
                            "fork source branch {} moved from {} to {fork_now}",
                            create.fork_from_branch, create.fork_from
                        )),
                    ));
                }
                draft.logical_parent = (create.fork_from != GENESIS_PREV).then_some(create.fork_from);
                create.fork_from
            }
            None => {
                let head = self.resolve_branch_head(branch)?;
                if head != expected_head {
                    return Err(BusError::Conflict(
                        ConflictReason::HeadMoved,
                        Detail::new(&format!("branch {branch} moved from {expected_head} to {head}")),
                    ));
                }
                draft.logical_parent = (head != GENESIS_PREV).then_some(head);
                head
            }
        };
        draft.branch = branch.to_string();
        draft.agent_coedited = coedited;
        // W3 release protection of `main` (`CORE.JRN.BR.NAME` REQ-006 / AC-4): evaluated
        // strictly under `commit_lock` against authoritative `self.branches` so a concurrent
        // `journal.protect_branch@1` on another branch cannot race into a duplicate event.
        if let DraftBody::Command(ref mut cmd) = draft.body {
            if cmd.class == SideEffect::W3 && branch == MAIN {
                if let Some(ref state) = self.branches {
                    let table = state.branches()?;
                    if let Some(be) = release_protection(&table, branch, cmd.class, &cmd.id) {
                        let ev = Event::new(EventType::new(be.type_id())?, be.body());
                        if cmd.event_sources.is_empty() && !cmd.events.is_empty() {
                            cmd.event_sources = vec![EventSource::Handler; cmd.events.len()];
                        }
                        cmd.events.push(ev.to_value());
                        cmd.event_sources.push(EventSource::BusRelease);
                        events.push(ev);
                    }
                }
            }
        }
        if let Some(moved) = head_move::move_of(events, branch)? {
            draft.logical_parent = Some(moved.to);
            draft.body = DraftBody::HeadMove(moved);
        }
        match promote::source_of(events, branch)? {
            Some(source_head) => draft.logical_parent = Some(source_head),
            None if route.promotion => return Err(invariant("a promotion that promotes nothing")),
            None => {}
        }
        if let (DraftBody::Command(cmd), Some(source)) = (&mut draft.body, &self.outputs) {
            cmd.outputs = outputs::checked(source.outputs(branch, events)?)?;
        }
        // The header of the session goes directly before its first entry (D-077).
        let opening = match &self.session {
            None => None,
            Some(session) => session.pending(tail_hash)?.map(|mut header| {
                header.time = self.env.now();
                header
            }),
        };
        draft.time = self.env.now();
        // Prepare optional idempotency row before staging hooks / appending.
        let idem_write = match idempotency {
            Some((key, args_digest)) => {
                let (result_json, result_digest) = match result {
                    Some(val) => {
                        let bytes = to_canonical_bytes(val).map_err(|e| {
                            BusError::Validation(
                                ValidationReason::Schema,
                                Detail::new(&format!("idempotency result is not canonical JSON: {e}")),
                            )
                        })?;
                        if bytes.len() > MAX_IDEMPOTENCY_RESULT_BYTES {
                            return Err(BusError::Validation(
                                ValidationReason::InputLimit,
                                Detail::new(&format!(
                                    "idempotency result is {} bytes, at most {MAX_IDEMPOTENCY_RESULT_BYTES}",
                                    bytes.len()
                                )),
                            ));
                        }
                        let digest = digest_bytes(&bytes);
                        (Some(bytes), digest)
                    }
                    None => (None, idempotency_no_result_digest()),
                };
                Some(IdempotencyWrite { key: key.clone(), args_digest: *args_digest, result_digest, result_json })
            }
            None => None,
        };
        // 2. build.
        let opening = opening.map(|header| self.build(header, tail_seq, tail_hash, None)).transpose()?;
        let (tail_seq, tail_hash) = match &opening {
            Some(b) => (b.entry.header.seq, b.entry.header.hash),
            None => (tail_seq, tail_hash),
        };
        let blobs = project_blob_refs(events)?;
        let built = if !has_record(&draft) {
            self.build(draft, tail_seq, tail_hash, reserved)?
        } else {
            // A replay record is never the reason why a command cannot commit (D-076).
            let fits = blobs.len().saturating_add(source_count(&draft)) <= MAX_BLOBS;
            let whole = if fits { self.build(draft.clone(), tail_seq, tail_hash, reserved) } else { Err(no_room()) };
            match whole {
                Ok(built) if payload_fits(&built.entry)? => built,
                _ => {
                    limit_record(&mut draft);
                    self.build(draft, tail_seq, tail_hash, reserved)?
                }
            }
        };
        // 3. stage and precommit.
        let command = (self.record(&built, decided_at)?, events.as_slice());
        let staged = match &opening {
            Some(b) => self.hooks.stage(&[(self.record(b, decided_at)?, &[]), command])?,
            None => self.hooks.stage(&[command])?,
        };
        // 4. append on the tail of step 1 (atomically with idempotency when present).
        let opening = opening.map(|b| {
            Box::new(AppendRequest {
                expected_prev: Some(b.entry.header.prev),
                salts: Some(RecordedSalts(b.entry.payload.salts)),
                ..AppendRequest::new(b.draft)
            })
        });
        let Built { draft, entry } = built;
        let req = AppendRequest {
            draft,
            blobs,
            expected_prev: Some(tail_hash),
            salts: Some(RecordedSalts(entry.payload.salts)),
            // In the same transaction: the journal gets both entries or neither (D-077).
            opening,
        };
        // The last moment to stop (D-093, 3).
        cancel.map_or(Ok(()), |c| c.check("cancel requested before the commit"))?;
        let append_res = match idem_write {
            Some(idem) => self.journal.append_idempotent(req, idem),
            None => self.journal.append(req),
        };
        let hash = match append_res {
            Ok(hash) => {
                landed.set(Landed::Yes);
                confirm_reservation();
                hash
            }
            Err(f) => {
                if f.outcome == AppendOutcome::Unknown {
                    landed.set(Landed::Unknown);
                    // The entry may have landed without being folded: keep the branch bound and poison.
                    confirm_reservation();
                    self.poison();
                }
                return Err(f.error);
            }
        };
        if hash != entry.header.hash {
            self.poison();
            return Err(invariant(&format!(
                "the journal appended {hash}, not the entry {} the hooks judged",
                entry.header.hash
            )));
        }
        // 5. install the staged hook states.
        if let Err(e) = staged.install() {
            self.poison();
            return Err(e);
        }
        Ok(hash)
    }

    pub(crate) fn commit_owned(
        &self,
        target: &mut TargetOwned,
        ctx: &HandlerCtx,
        agent_sid: Option<&JournalSessionId>,
        draft: EntryDraft,
        events: &mut Vec<Event>,
        result: Option<&CValue>,
    ) -> Result<EntryHash, BusError> {
        let route = &target.route;
        let branch = target.branch.as_str();
        let head = target.head;
        let coedited = target.coedited;
        let create = target.create_agent_branch.as_ref();
        let idem = target.idempotency.as_ref();
        let reservation = &mut target.reservation;
        let mut confirm = || reservation.confirm();
        self.commit_common(
            ctx.entry_salts(),
            // The scheduler has ended the job as succeeded: from then on nobody can cancel it.
            Deed { cancel: None, acted: ctx.has_acted_outside(), landed: &Cell::default() },
            route,
            branch,
            head,
            coedited,
            create,
            idem,
            ctx.principal(),
            agent_sid,
            draft,
            events,
            result,
            &mut confirm,
        )
    }

    fn build(
        &self,
        draft: EntryDraft,
        tail_seq: u64,
        prev: Digest,
        reserved: Option<&RecordedSalts>,
    ) -> Result<Built, BusError> {
        let seq = tail_seq.checked_add(1).ok_or_else(|| invariant("sequence overflow"))?;
        let entry = match reserved {
            Some(salts) => build(&draft, seq, prev, &mut salts.clone()),
            None => build(&draft, seq, prev, &mut OsSalts),
        }
        .map_err(|e| match e {
            fid_journal::EntryError::RngUnavailable => {
                BusError::Internal(InternalReason::JournalUnavailable, Detail::new(&e.to_string()))
            }
            other => invariant(&format!("entry does not build: {other}")),
        })?;
        Ok(Built { draft, entry })
    }
}

/// How many files the replay record of `draft` names.
fn source_count(draft: &EntryDraft) -> usize {
    match &draft.body {
        DraftBody::Command(CommandDraft { replay: Some(record), .. }) => record.blobs().len(),
        _ => 0,
    }
}

fn has_record(draft: &EntryDraft) -> bool {
    matches!(&draft.body, DraftBody::Command(CommandDraft { replay: Some(_), .. }))
}

fn no_room() -> BusError {
    invariant("the entry has no room for its replay record")
}

fn payload_fits(entry: &Entry) -> Result<bool, BusError> {
    let bytes = to_canonical_bytes(&entry.payload.to_value())
        .map_err(|e| invariant(&format!("the payload is not canonical: {e}")))?;
    Ok(bytes.len() <= MAX_PAYLOAD_BYTES)
}

/// The key in the context of a replay record that names the channel of the call, such as `gui` or `cli`. It is what a
/// record says beyond "a person" and "a script" (D-072). A replay gives a person of the window the rights of the
/// window, and otherwise takes no notice of it.
pub const CHANNEL_CONTEXT: &str = "channel";

/// Leaves only the context in the replay record of `draft`, and says so.
fn limit_record(draft: &mut EntryDraft) {
    if let DraftBody::Command(CommandDraft { replay: Some(record), .. }) = &mut draft.body {
        let context = std::mem::take(&mut record.context);
        let gaps = [crate::observe::RECORD_LIMIT.to_string()].into();
        **record = ReplayRecord { context, gaps, ..ReplayRecord::default() };
    }
}

/// Whoever approves such a request could not see what it does, nor could it be run.
fn not_whole() -> BusError {
    let why = "a request cannot hold arguments that the journal does not keep whole";
    BusError::Validation(ValidationReason::Schema, Detail::new(why))
}

/// Whether the entry of a call is in the journal.
#[derive(Clone, Copy, Default)]
enum Landed {
    #[default]
    No,
    Unknown,
    Yes,
}

/// What the commit of a call has to know of what the call did.
struct Deed<'a> {
    /// What stops the commit.
    cancel: Option<&'a CancelToken>,
    /// The command has acted outside the project.
    acted: bool,
    landed: &'a Cell<Landed>,
}

/// Stage 3 outcome when proceeding to Stage 4..8.
enum Stage3Exec {
    Handler { approval: Option<Event> },
    Egress(Box<crate::policy::egress::Cleared>),
}

impl Bus {
    /// Whether the parameters say `dry_run: true` and the handler answers a dry run. It is the same request
    /// as the one of the surface, and must not come back as committed.
    pub(crate) fn asks_for_dry_run(&self, inv: &Invocation) -> bool {
        matches!(&inv.params, CValue::Obj(p) if p.get("dry_run") == Some(&CValue::Bool(true)))
            && self.handle.handlers.answers_dry_run(inv.command.as_str())
    }

    /// The answer of a dry run, if the handler has one that holds for it.
    fn dry_answer(&self, inv: &Invocation, result: Option<CValue>) -> Option<CValue> {
        result.filter(|_| self.handle.handlers.answers_dry_run(inv.command.as_str()))
    }

    /// True only for an installed R0 handler in this exact bus. A caller that
    /// needs a read-only probe must check before dispatching.
    pub fn is_r0(&self, command: &CommandId) -> bool {
        self.handle.handlers.def(command.as_ref()).is_ok_and(|d| d.side_effect == SideEffect::R0)
    }
    /// A bus over `parts`, with no hooks, branch state, output source, reason parameters, egress config,
    /// handshake hosts, job scheduler, or probe.
    pub fn new(parts: BusParts) -> Bus {
        let handle = BusHandle {
            table: parts.table,
            handlers: Arc::new(parts.handlers),
            router: parts.router,
            journal: parts.journal,
            streams: parts.streams,
            env: parts.env,
            stream: Arc::from(parts.stream),
            manifests: parts.manifests,
            hooks: Arc::new(Hooks::default()),
            branches: None,
            outputs: None,
            reasons: Arc::new(BTreeMap::new()),
            session: None,
            replay: None,
            probe: Arc::new(NoProbe),
            egress: None,
            handshake_hosts: None,
            sync: Arc::new(BusSync {
                branch_locks: BranchLocks::new(),
                commit_lock: Mutex::new(()),
                poisoned: AtomicBool::new(false),
            }),
        };
        Bus {
            handle,
            long_running: BTreeSet::new(),
            checked_before_filing: BTreeSet::new(),
            without_handler: BTreeSet::new(),
            decision_state: None,
            requests: None,
            scheduler: None,
            snapshot_provider: None,
            recorded: false,
        }
    }

    /// Registers a commit hook; hooks run in registration order. Call [`Bus::rebuild_hooks`]
    /// after registering hooks on a reopened project so every hook folds existing entries.
    pub fn register_hook(&mut self, hook: Arc<dyn CommitHook>) {
        Arc::make_mut(&mut self.handle.hooks).list.push(hook);
    }

    /// Attaches the authoritative [`BranchState`] (typically the same [`crate::route::BranchHook`]
    /// registered via [`Bus::register_hook`]) used by the bus's independent co-editing backstop,
    /// lazy agent-branch planner, and W3 release protection of `main`.
    pub fn set_branch_state(&mut self, state: Arc<dyn BranchState>) {
        self.handle.branches = Some(state);
    }

    /// Sets what names the entities that a commit changes. Without it the bus records no outputs.
    pub fn set_output_source(&mut self, source: Arc<dyn OutputSource>) {
        self.handle.outputs = Some(source);
    }

    /// Sets what opens the journal session of this bus. Without it no `session_header` is
    /// written.
    pub fn set_session_start(&mut self, session: Arc<dyn SessionStart>) {
        self.handle.session = Some(session);
    }

    /// Commits a replay record with every entry ([`crate::observe`], D-076). `context` holds
    /// the inputs that all handlers of the project share. Only a composition whose handlers
    /// record everything they observe may set it: the record claims that nothing is missing.
    pub fn set_replay_context(&mut self, context: BTreeMap<String, String>) {
        self.handle.replay = Some(Arc::new(context));
    }

    /// Records the top-level string parameter `field` of `command` as its entries' `reason`
    /// (CORE.JRN.ENTRY `reason_commit`; CORE.JRN.UNDO.SUPER records `reason` so). A call
    /// without the parameter has no reason; a non-string value is `validation/schema`. A
    /// second registration for the same command is `internal/invariant_violated`.
    pub fn set_reason_param(&mut self, command: &CommandId, field: &str) -> Result<(), BusError> {
        if self.handle.reasons.contains_key(command.as_str()) {
            return Err(invariant(&format!("the reason parameter of {command} is already set")));
        }
        Arc::make_mut(&mut self.handle.reasons).insert(command.as_str().to_string(), field.to_string());
        Ok(())
    }

    /// Sets the stage probe (tests).
    pub fn set_probe(&mut self, probe: Arc<dyn StageProbe>) {
        self.handle.probe = probe;
    }

    /// Attaches startup-only egress configuration (`BlobStore`, `DestinationsSource`,
    /// `OwnedTransports`, and optional `ApprovalDialog`) (`CORE.BUS.POL.EGRESS` obligations).
    pub fn set_egress(&mut self, config: EgressConfig) {
        self.handle.egress = Some(Arc::new(config));
    }

    /// Attaches the administrator-configured driver-host endpoint allowlist source for
    /// executing `R0` commands declaring `network: "device"` (`CORE.BUS.POL.EGRESS` REQ-010).
    pub fn set_handshake_hosts(&mut self, source: Arc<dyn HandshakeHostsSource>) {
        self.handle.handshake_hosts = Some(source);
    }

    /// Attaches the [`JobScheduler`] implementation (e.g. `fid_jobs::BusJobScheduler`) used
    /// for commands marked via [`Bus::mark_long_running`] (`REQ-004`, `AC-4`).
    pub fn set_job_scheduler(&mut self, scheduler: Arc<dyn JobScheduler>) {
        self.scheduler = Some(scheduler);
    }

    /// Makes this the bus on which a replay runs one recorded command again.
    pub(crate) fn set_recorded(&mut self) {
        self.recorded = true;
    }

    /// Attaches an optional [`StateSnapshotProvider`] supplying owned [`StateView`] snapshots
    /// for long-running background jobs when [`ExecuteExtras::owned_view`] and
    /// [`StateView::snapshot`] are not present.
    pub fn set_snapshot_provider(&mut self, provider: Arc<dyn StateSnapshotProvider>) {
        self.snapshot_provider = Some(provider);
    }

    /// The state that a person decides on: that of the working branch. Without it a request is only looked at on the
    /// state of the call.
    pub fn set_decision_state(&mut self, state: Arc<dyn DecisionState>) {
        self.decision_state = Some(state);
    }

    /// Where the pending requests are. Without it none can be approved by its ID.
    pub fn set_requests(&mut self, requests: Arc<dyn RequestSource>) {
        self.requests = Some(requests);
    }

    /// Says that this program cannot run `command`. A person could not approve a request for it, so where a call would
    /// file one, the command is unknown, in the words for one that does not exist.
    pub fn no_requests_for(&mut self, command: CommandId) {
        self.without_handler.insert(command);
    }

    /// Has a request for `command` refused whose parameters rule it out. For that its handler makes a dry run, for the
    /// one who asks, before the request is filed. For no other command a handler runs then. One that needs the network
    /// or a machine is refused with `internal/invariant_violated`: it has no dry run without them. So is one that this bus does not have.
    pub fn check_before_filing(&mut self, command: CommandId) -> Result<(), BusError> {
        if self.handle.table.def_by_id(&command).is_none_or(|def| permits_network(def.side_effect)) {
            return Err(invariant(&format!("{} has no dry run that stays on this computer", command.as_str())));
        }
        self.checked_before_filing.insert(command);
        Ok(())
    }

    /// Marks `command` as long-running (`REQ-004`, `AC-4`): live calls passing Stage 5 are
    /// handed to the configured [`JobScheduler`] and return [`CommandResult::Job`].
    /// Refuses `X1` / `egress.send@1` commands with `policy/class_forbidden`.
    pub fn mark_long_running(&mut self, command: CommandId) -> Result<(), BusError> {
        let is_x1 = command.name() == SEND_COMMAND
            || self.handle.table.def_by_id(&command).is_some_and(|d| d.side_effect == SideEffect::X1);
        if is_x1 {
            return Err(BusError::Policy(
                PolicyReason::ClassForbidden,
                Detail::new(&format!("X1 egress command {command} cannot be marked long-running")),
            ));
        }
        self.long_running.insert(command);
        Ok(())
    }

    /// Whether the bus is poisoned (module docs): a failure with an unknown or inconsistent
    /// outcome after the precommit, or a panic while the commit lock was held.
    pub fn is_poisoned(&self) -> bool {
        self.handle.is_poisoned()
    }

    /// How many calls hold or wait for `branch`'s writer ticket (CORE.BUS.ROUTE REQ-005);
    /// 0 when no call is writing it.
    pub fn branch_writers(&self, branch: &str) -> u64 {
        self.handle.sync.branch_locks.queued(branch)
    }

    /// Records `stage` as the one running (for [`Bus::execute_staged`]), then calls the probe.
    fn enter(&self, at: &Cell<Option<Stage>>, stage: Stage) -> Result<(), BusError> {
        at.set(Some(stage));
        self.handle.probe.enter(stage)
    }

    /// Runs one invocation (module docs). Any error returns at once and changes nothing.
    pub fn execute(&self, call: &Call<'_>, inv: &Invocation) -> Result<CommandResult, BusError> {
        self.execute_with(call, inv, ExecuteExtras::default())
    }

    /// Runs one invocation with optional per-call [`ExecuteExtras`] (single-use
    /// [`EgressApproval`], owned [`StateView`] snapshot for long-running jobs, and job opts).
    pub fn execute_with(
        &self,
        call: &Call<'_>,
        inv: &Invocation,
        extras: ExecuteExtras,
    ) -> Result<CommandResult, BusError> {
        self.run(call, inv, extras, true, &Cell::new(None))
    }

    /// Convenience wrapper over [`Bus::execute_with`] carrying an optional single-use
    /// [`EgressApproval`] for `egress.send@1` (`CORE.BUS.POL.EGRESS`).
    pub fn execute_with_egress(
        &self,
        call: &Call<'_>,
        inv: &Invocation,
        approval: Option<EgressApproval>,
    ) -> Result<CommandResult, BusError> {
        self.execute_with(call, inv, ExecuteExtras { egress_approval: approval, ..ExecuteExtras::default() })
    }

    /// [`Bus::execute`], also reporting the stage an error was raised in (CORE.BUS.PORT
    /// REQ-012): the last stage entered, or `None` for an error raised outside the stages
    /// (deriving the principal from the channel, which CORE.BUS.PORT reports as `session`).
    /// Disables async background job hand-off so synchronous ports fail closed before
    /// spawning any job.
    pub(crate) fn execute_staged(
        &self,
        call: &Call<'_>,
        inv: &Invocation,
    ) -> Result<CommandResult, (Option<Stage>, BusError)> {
        let at = Cell::new(None);
        self.run(call, inv, ExecuteExtras::default(), false, &at).map_err(|e| (at.get(), e))
    }

    fn run(
        &self,
        call: &Call<'_>,
        inv: &Invocation,
        extras: ExecuteExtras,
        allow_async: bool,
        at: &Cell<Option<Stage>>,
    ) -> Result<CommandResult, BusError> {
        let (running, landed) = (Cell::new(None), Cell::default());
        let ran = self.run_stages(call, inv, extras, allow_async, at, (&running, &landed));
        let ran = if inv.command.name() == APPROVE_REQUEST { ran.map(with_its_command) } else { ran };
        ran.map_err(|e| {
            if !running.take().is_some_and(|ctx: HandlerCtx| ctx.has_acted_outside()) {
                return e;
            }
            // The caller has to know that something was done, and whether an entry tells it: who does it
            // again because none seems to be there does it twice.
            e.after(match landed.get() {
                Landed::No => "the command has already acted, and the journal does not hold it",
                Landed::Unknown => "the command has already acted, and it is not known whether the journal holds it",
                Landed::Yes => "the command has already acted, and the journal holds its entry",
            })
        })
    }

    /// The call that the request named in `inv` asks for, as its approval, and the requests that there are.
    fn approving(&self, inv: &Invocation) -> Result<(Invocation, RequestBook), BusError> {
        if inv.approval_of.is_some() || !inv.consumed_r1.is_empty() || inv.program_step.is_some() {
            return Err(BusError::Validation(
                ValidationReason::Schema,
                Detail::new("an approval takes no other approval, consumed results or program step"),
            ));
        }
        let id = approved_request(&inv.params)?;
        let Some(source) = &self.requests else {
            return Err(BusError::Precondition(
                PreconditionReason::CapabilityMissing,
                Detail::new("this program does not keep requests"),
            ));
        };
        let book = source.book()?;
        let command = book.waiting(&id)?.command().clone();
        if let Some(why) = source.refused(&command) {
            return Err(BusError::Precondition(PreconditionReason::CapabilityMissing, Detail::new(&why)));
        }
        let params = source.asked(&id)?.ok_or_else(|| invariant("a request without its parameters"))?;
        Ok((Invocation { command, params, approval_of: Some(id), ..inv.clone() }, book))
    }

    /// The stages of a call. `running` holds its context until it is done with its entry, and `landed` says
    /// whether that is in the journal.
    fn run_stages(
        &self,
        call: &Call<'_>,
        inv: &Invocation,
        extras: ExecuteExtras,
        allow_async: bool,
        at: &Cell<Option<Stage>>,
        (running, landed): (&Cell<Option<HandlerCtx>>, &Cell<Landed>),
    ) -> Result<CommandResult, BusError> {
        // 1. resolve
        self.enter(at, Stage::Resolve)?;
        let derived = call.sessions.derive_principal(call.channel).inspect_err(|_| at.set(None))?;
        // `request.file_request@1` names the command that the request is for: that command goes
        // through the same stages, and the authorise stage files it instead of running it.
        let asked = if inv.command.name() == FILE_REQUEST && inv.command.major() == 1 {
            self.handle.table.resolve_id(&inv.command, &derived)?;
            if inv.approval_of.is_some() || !inv.consumed_r1.is_empty() || inv.program_step.is_some() {
                return Err(BusError::Validation(
                    ValidationReason::Schema,
                    Detail::new("a request takes no approval, consumed results or program step"),
                ));
            }
            let (command, params) = asked_command(&inv.params)?;
            Some(Invocation { command, params, ..inv.clone() })
        } else {
            None
        };
        let filing = asked.is_some();
        // `request.approve_request@1` names a request: the command that it holds goes through the same stages, with
        // the parameters that it was filed with, and its entry closes the request.
        let approving = if inv.command.name() == APPROVE_REQUEST && inv.command.major() == 1 {
            self.handle.table.resolve_id(&inv.command, &derived)?;
            Some(self.approving(inv)?)
        } else {
            None
        };
        let (approved, book) = approving.unzip();
        let inv = asked.as_ref().or(approved.as_ref()).unwrap_or(inv);
        // The state of the project does not hold the requests.
        let requests = book.as_ref().map(|b: &RequestBook| b.view(call.view.head()));
        let decided_on = requests.as_ref().map_or(call.view, |r| r as &dyn StateView);
        let ask = match &inv.approval_of {
            _ if filing => Ask::File,
            Some(request) => Ask::Approve(request),
            None if inv.for_run && RUN_RECORDS.contains(&inv.command.as_str()) => Ask::Host,
            None => Ask::Run,
        };
        let resolved = match ask {
            Ask::Host => self.handle.table.resolve_for_host(&inv.command, &derived)?,
            _ => self.handle.table.resolve_id(&inv.command, &derived)?,
        };
        let def = resolved.def();
        if filing {
            if is_mcp_channel(call.channel.kind()) || derived.kind() == PrincipalKind::Agent {
                authorise_projection(ChannelKind::Mcp, def)?;
            }
            // Nobody could carry it out.
            if self.without_handler.contains(&inv.command) {
                return Err(crate::validate::unknown_command(&def.id, def.major));
            }
        }
        // 2. validate
        self.enter(at, Stage::Validate)?;
        let mut validated = resolved.validate_value(&inv.params, call.view).map_err(BusError::from)?;
        let read = is_read(def.side_effect);
        // The handler may keep less of its arguments in the journal (D-110).
        let kept = self.handle.handlers.kept_params(inv.command.as_str(), validated.params());
        let shortened = kept.is_some();
        if let Some(kept) = kept {
            validated.keep(def, kept);
        }
        if read {
            read_envelope(inv)?;
        }
        // 3. authorise
        self.enter(at, Stage::Authorise)?;
        check_paths(&derived, def, &inv.params, self.recorded)?;
        check_handles(def, &inv.params)?;
        if inv.idempotency_key.is_some() && (shortened || has_raw_path(def, &inv.params)) {
            // The project keeps the name of the file only, so another file of that name would pass for a
            // retry (D-110).
            return Err(BusError::Validation(
                ValidationReason::Schema,
                Detail::new("an idempotency key needs arguments that the journal keeps whole, not a path"),
            ));
        }
        let ExecuteExtras { egress_approval, owned_view, job_opts } = extras;
        let (principal, exec_mode, idem_kind) = if def.side_effect == SideEffect::X1 {
            let (principal, decision) = authorise_egress(
                &Call { sessions: call.sessions, channel: call.channel, view: decided_on, roots: call.roots },
                ask,
                &derived,
                def,
                &validated,
                egress_approval,
                self.handle.egress.as_deref(),
                self.handle.env.as_ref(),
            )?;
            match decision {
                EgressDecision::File(_) if shortened => return Err(not_whole()),
                EgressDecision::File(filing) => {
                    return self.file(call, inv, &principal, &filing, (&resolved, &validated), at)
                }
                EgressDecision::Send(cleared) => {
                    let idem_kind = match cleared.request_approval() {
                        Some(a) => {
                            let req_id = inv
                                .approval_of
                                .ok_or_else(|| invariant("egress Send has request_approval without approval_of"))?;
                            IdempotencyKind::RunApproved {
                                request: req_id,
                                command_name: &def.id,
                                command_major: def.major,
                                params_commitment: a.params_commitment(),
                            }
                        }
                        None => IdempotencyKind::Run,
                    };
                    (principal, Stage3Exec::Egress(cleared), idem_kind)
                }
            }
        } else {
            if egress_approval.is_some() {
                return Err(BusError::Policy(
                    PolicyReason::NoApproval,
                    Detail::new("egress_approval applies to X1 commands only"),
                ));
            }
            let authorised = authorise(call.sessions, call.channel, def, validated.params(), ask, decided_on)?;
            let (principal, decision) = authorised.into_parts();
            let (approval, idem_kind) = match decision {
                Decision::File(_) if shortened => return Err(not_whole()),
                Decision::File(filing) => {
                    return self.file(call, inv, &principal, &filing, (&resolved, &validated), at)
                }
                Decision::RunApproved(a) => {
                    let req_id = inv.approval_of.ok_or_else(|| invariant("RunApproved without approval_of"))?;
                    (
                        Some(a.event()?),
                        IdempotencyKind::RunApproved {
                            request: req_id,
                            command_name: &def.id,
                            command_major: def.major,
                            params_commitment: a.params_commitment(),
                        },
                    )
                }
                Decision::Run => (None, IdempotencyKind::Run),
            };
            (principal, Stage3Exec::Handler { approval }, idem_kind)
        };
        // 4. precondition
        self.enter(at, Stage::Precondition)?;
        resolved.check_preconditions(validated.params(), call.roots)?;
        let seed = self.handle.env.seed();
        let ctx = HandlerCtx::derive(call.sessions, call.channel, seed, call.channel.cancel())?;
        if shortened {
            ctx.record().gap(KEPT_ARGUMENTS)?;
        }
        running.set(Some(ctx.clone()));
        // 5. route
        let target = if read {
            None
        } else {
            self.enter(at, Stage::Route)?;
            match self.route(call, inv, &principal, def, &validated, idem_kind, &ctx)? {
                GuardOutcome::Proceed(t) => Some(t),
                GuardOutcome::Replay { entry, result, events } => {
                    self.handle.refuse_if_poisoned()?;
                    if inv.dry_run {
                        return Ok(CommandResult::DryRun { events, answer: None });
                    }
                    return Ok(CommandResult::Done { result, events, entry: Some(entry), activity: None });
                }
            }
        };

        ctx.stops_call().check("cancel requested before the handler")?;
        // Long-running job hand-off (REQ-004, REQ-005, AC-4, AC-5): only for live (non-dry-run)
        // commands explicitly registered as long-running. Fast path for R0 / sync commands does
        // a single `BTreeSet::is_empty()` check with zero allocations or locks.
        if !inv.dry_run && !self.long_running.is_empty() && self.long_running.contains(&inv.command) {
            if !allow_async {
                at.set(Some(Stage::Route));
                return Err(BusError::Precondition(
                    PreconditionReason::CapabilityMissing,
                    Detail::new("synchronous bus port cannot start long-running background jobs"),
                ));
            }
            let approval = match exec_mode {
                Stage3Exec::Handler { approval } if def.side_effect != SideEffect::X1 => approval,
                _ => {
                    return Err(BusError::Policy(
                        PolicyReason::ClassForbidden,
                        Detail::new("X1 egress commands cannot execute as background jobs"),
                    ));
                }
            };
            let Some(scheduler) = self.scheduler.as_ref() else {
                return Err(BusError::Precondition(
                    PreconditionReason::CapabilityMissing,
                    Detail::new("long-running command requires a configured JobScheduler"),
                ));
            };
            if !read {
                self.handle.refuse_if_poisoned()?;
            }
            let (snap_branch, expected_head, read_branch) = match &target {
                // The guard has found that the call's state is that of a branch that is still to be made.
                Some(t) if t.create_agent_branch.is_some() => (t.branch.clone(), call.view.head(), None),
                Some(t) => (t.branch.clone(), t.head, None),
                None => {
                    let b = self.handle.router.branch(&principal, call.channel, def)?;
                    (b.clone(), call.view.head(), Some(b))
                }
            };
            let owned = resolve_owned_view(
                owned_view,
                call.view,
                self.snapshot_provider.as_deref(),
                &snap_branch,
                expected_head,
            )?;
            let seed = self.handle.env.seed();
            let base_ctx = HandlerCtx::derive(call.sessions, call.channel, seed, CancelToken::never())?
                .with_review_branch(if principal.kind() == PrincipalKind::Agent {
                    self.handle.router.review_branch(call.channel)?
                } else {
                    None
                })
                .with_commit_branch(target.as_ref().map(|t| t.branch.as_str()))
                .with_for_run(inv.for_run);
            let session_handle = SessionHandle::from_session(call.channel.session());
            let (mode, released_ticket) = match target {
                Some(t) => {
                    let Target { route, branch, head, coedited, create_agent_branch, idempotency, reservation, ticket } =
                        *t;
                    let agent_sid =
                        if principal.kind() == PrincipalKind::Agent && route.branch.owner() != Owner::Agent && coedited
                        {
                            branch_session_id(call.channel.session()).ok()
                        } else {
                            None
                        };
                    let owned_res = reservation.into_owned(Arc::clone(&self.handle.router), session_handle);
                    let idem_owned = IdempotencyKindOwned::from_borrowed(idem_kind)?;
                    (
                        DeferredMode::Commit(Box::new(DeferredCommitState {
                            route,
                            branch,
                            head,
                            coedited,
                            create_agent_branch,
                            idempotency,
                            idem_kind: idem_owned,
                            reservation: owned_res,
                            agent_sid,
                            approval,
                        })),
                        Some(ticket),
                    )
                }
                None => {
                    let branch = read_branch.unwrap_or_else(|| MAIN.to_string());
                    (DeferredMode::Read(DeferredReadState { branch, locality: locality(call.channel.kind()) }), None)
                }
            };
            if shortened {
                base_ctx.record().gap(KEPT_ARGUMENTS)?;
            }
            let submitted = build_submitted_job(
                self.handle.clone(),
                inv.clone(),
                principal,
                def.clone(),
                validated,
                seed,
                base_ctx,
                owned,
                mode,
                job_opts,
            )?;
            // CRITICAL AC-5: release per-branch writer ticket BEFORE submitting so concurrent
            // writers on the same branch proceed freely while the long-running job runs.
            drop(released_ticket);
            let job_id = scheduler.submit(submitted)?;
            return Ok(CommandResult::Job { job_id });
        }

        // 6. handler  &  7. effects
        self.enter(at, Stage::Handler)?;
        ctx.stops_call().check("cancel requested before the handler")?;
        let ctx = ctx
            .with_review_branch(if principal.kind() == PrincipalKind::Agent {
                self.handle.router.review_branch(call.channel)?
            } else {
                None
            })
            .with_commit_branch(target.as_ref().map(|t| t.branch.as_str()))
            .with_for_run(inv.for_run);
        let (mut events, mut sources, result, mut prepared) = match exec_mode {
            Stage3Exec::Egress(cleared) => {
                let sent = execute_egress_send(def, cleared, inv.dry_run, self.handle.egress.as_deref(), &ctx)?;
                if !inv.dry_run {
                    ctx.acted_outside();
                }
                ctx.record().gap(EGRESS_RESPONSE)?;
                self.enter(at, Stage::Effects)?;
                effects_check(def, &sent.events)?;
                resolved.validate_result(&sent.result)?;
                let mut events = sent.events;
                let mut sources = vec![EventSource::Handler; events.len()];
                if let Some(a) = sent.request_approval {
                    events.push(a.event()?);
                    sources.push(EventSource::BusApproval);
                }
                (events, sources, Some(sent.result), PreparedBatch::new(Vec::new()))
            }
            Stage3Exec::Handler { approval } => {
                // A handler that appends its own entry does so under the commit lock, on a bus
                // that could commit now.
                let own = own_entry(&def.id, def.major).filter(|_| !inv.dry_run);
                let _lock = match own {
                    Some(main_only) => {
                        if approval.is_some() {
                            return Err(invariant("a command that appends its own entry cannot carry an approval"));
                        }
                        if main_only && target.as_ref().is_none_or(|t| t.branch.as_str() != MAIN) {
                            return Err(BusError::Policy(
                                PolicyReason::BadRoot,
                                Detail::new(&format!("{} is only allowed on branch main", inv.command.as_str())),
                            ));
                        }
                        let Ok(lock) = self.handle.sync.commit_lock.lock() else {
                            self.handle.poison();
                            return Err(invariant(
                                "an earlier commit panicked; the bus is poisoned; reopen the project",
                            ));
                        };
                        self.handle.refuse_if_poisoned()?;
                        Some(lock)
                    }
                    None => None,
                };
                let append_unknown = Cell::new(false);
                let ran = run_stage_with_permits(
                    &self.handle.handlers,
                    inv.command.as_str(),
                    def,
                    call.view,
                    validated.params(),
                    &ctx,
                    inv.dry_run,
                    self.handle.handshake_hosts.as_deref(),
                    &append_unknown,
                    &self.handle.table,
                );
                if own.is_some() && append_unknown.get() {
                    self.handle.poison();
                }
                let ran = ran?;
                if !inv.dry_run && ctx.stops_commit(def.side_effect).is_none() {
                    // A machine has moved, or the like.
                    ctx.acted_outside();
                }
                self.enter(at, Stage::Effects)?;
                let committed = ran.committed();
                if committed.is_some() != own.is_some() {
                    return Err(invariant(&format!(
                        "{} {} its own entry",
                        inv.command.as_str(),
                        if own.is_some() { "did not append" } else { "may not append" }
                    )));
                }
                let unchanged = def.side_effect == SideEffect::W1 && approval.is_none() && ran.unchanged();
                let CheckedOutcome { checked, result, prepared: raw_prepared } = ran.check(&ctx)?;
                let prepared = PreparedBatch::new(raw_prepared);
                check_prepared_allowed(&prepared, def, inv.dry_run, read)?;
                if let Some(ref val) = result {
                    resolved.validate_result(val)?;
                }
                let (_, _, mut events) = checked.into_parts();
                if let Some(entry) = committed {
                    return Ok(CommandResult::Done { result, events, entry: Some(entry), activity: None });
                }
                no_full_paths(def, &inv.params, validated.entry_params(), &events, ctx.record())?;
                if unchanged {
                    return Ok(if inv.dry_run {
                        CommandResult::DryRun { events, answer: self.dry_answer(inv, result) }
                    } else {
                        CommandResult::Done { result, events, entry: None, activity: None }
                    });
                }
                // The stage that added each event, recorded in the entry header (CORE.JRN.ENTRY
                // REQ-013): optional `BranchCreated` from `bus_route`, then handler events, then
                // the authorisation stage's `RequestApproved`, then optional W3 `BranchProtected`.
                let mut sources = vec![EventSource::Handler; events.len()];
                if let Some(a) = approval {
                    events.push(a);
                    sources.push(EventSource::BusApproval);
                }
                (events, sources, result, prepared)
            }
        };
        if let Some(create) = target.as_ref().and_then(|t| t.create_agent_branch.as_ref()) {
            let created = self.handle.plan_lazy_branch_event(create)?;
            events.insert(0, created);
            sources.insert(0, EventSource::BusRoute);
        }
        if inv.dry_run {
            if let Some(ref t) = target {
                self.handle.refuse_if_poisoned()?;
                if def.side_effect == SideEffect::W3 && t.branch.as_str() == MAIN {
                    if let Some(ref state) = self.handle.branches {
                        let table = state.branches()?;
                        if let Some(be) = release_protection(&table, &t.branch, def.side_effect, &def.id) {
                            events.push(Event::new(EventType::new(be.type_id())?, be.body()));
                        }
                    }
                }
            }
            return Ok(CommandResult::DryRun { events, answer: self.dry_answer(inv, result) });
        }
        let Some(mut target) = target else {
            let branch = self.handle.router.branch(&principal, call.channel, def)?;
            return self.handle.hand_off_read_owned(
                &branch,
                locality(call.channel.kind()),
                inv,
                &principal,
                def,
                &validated,
                seed,
                events,
                &sources,
                result,
            );
        };
        // 8. commit
        self.enter(at, Stage::Commit)?;
        let mut draft = self.handle.command_draft(
            &principal,
            def,
            &validated,
            &events,
            &sources,
            &target.branch,
            &self.handle.stream,
            seed,
            inv.consumed_r1.clone(),
            inv,
            unset_time(),
        )?;
        draft.agent_coedited = target.coedited;
        if let DraftBody::Command(c) = &mut draft.body {
            c.replay = self.handle.replay_record(ctx.record(), principal.channel())?;
            ctx.record().add_algorithms(&mut c.algorithms)?;
        }
        let hash = self.commit(
            &mut target,
            (
                &principal,
                ctx.entry_salts(),
                Deed { cancel: ctx.stops_commit(def.side_effect), acted: ctx.has_acted_outside(), landed },
            ),
            call.channel,
            draft,
            &mut events,
            result.as_ref(),
        )?;
        running.set(None);
        // REQ-011 / AC-11: place prepared files STRICTLY AFTER commit returns Ok(hash).
        prepared.place_all()?;
        Ok(CommandResult::Done { result, events, entry: Some(hash), activity: None })
    }

    /// The route stage of a commit-class call. What the handler does ahead ([`Handler::ahead`]) comes
    /// before the call queues for the branch.
    #[allow(clippy::too_many_arguments)]
    fn route<'r, 'c>(
        &'r self,
        call: &Call<'c>,
        inv: &Invocation,
        principal: &Principal,
        def: &CommandDef,
        validated: &Validated,
        idem_kind: IdempotencyKind<'_>,
        ctx: &HandlerCtx,
    ) -> Result<GuardOutcome<'r, 'c>, BusError> {
        let route_target = self.handle.router.route(principal, call.channel, def, self.handle.journal.as_ref())?;
        let reservation = TentativeReservationGuard::new(self.handle.router.as_ref(), call.channel, &route_target);
        check_agent_branch(
            principal,
            &route_target,
            call.channel,
            self.handle.branches.as_deref(),
            (inv.command.as_str(), self.handle.journal.as_ref()),
        )?;
        // An approval holds for one run only, and only the look at the head after the call has its turn
        // tells whether somebody else has used it. So nothing is done ahead on the strength of one.
        let may = !inv.dry_run && inv.approval_of.is_none() && def.side_effect != SideEffect::X1;
        if may && !self.long_running.contains(&inv.command) {
            // Nothing is done for a call that the guard will refuse, or answer from an earlier one.
            let new = match self.known(inv, route_target.branch.as_str(), validated.entry_params(), idem_kind)? {
                Known::New(_) => true,
                Known::Replay { .. } => false,
            };
            let expected = match inv.expected_head {
                Some(head) => self.base(&route_target, call.channel)?.0 == head,
                None => true,
            };
            if let (true, true, Ok(handler)) = (new, expected, self.handle.handlers.get(inv.command.as_str())) {
                self.handle.refuse_if_poisoned()?;
                ctx.cancel().check("cancel requested before the handler")?;
                handler.ahead(validated.params(), ctx).map_err(HandlerError::into_bus_error)?;
            }
        }
        self.guard(call, inv, principal, route_target, reservation, validated.entry_params(), idem_kind, ctx)
    }

    /// The branch's writer ticket (CORE.BUS.ROUTE REQ-005; taken while the call holds no
    /// other bus lock), then, under it, the route guards:
    /// 1. re-verify agent branch / co-editing authorisation (closing same-branch revocation
    ///    TOCTOU before running the handler, REQ-002);
    /// 2. idempotency lookup (BEFORE `expected_head`/`view.head()`, so post-crash retries with
    ///    a now-stale `expected_head` replay the original committed result, AC-7);
    /// 3. `expected_head` (`conflict/expected_head_mismatch` naming the current head, REQ-004);
    /// 4. the view's head against the branch head (or fork head for a lazily created agent
    ///    branch).
    #[allow(clippy::too_many_arguments)]
    fn guard<'r, 'c>(
        &'r self,
        call: &Call<'c>,
        inv: &Invocation,
        principal: &Principal,
        route: RouteTarget,
        reservation: TentativeReservationGuard<'r, 'c>,
        entry_params: &CValue,
        idem_kind: IdempotencyKind<'_>,
        ctx: &HandlerCtx,
    ) -> Result<GuardOutcome<'r, 'c>, BusError> {
        let ticket = self.handle.sync.branch_locks.acquire_unless(&route.branch, &ctx.stops_call())?;
        // Re-verify co-editing / agent branch authority immediately after acquiring the branch
        // ticket so a revocation that committed while we queued fails fast before any work.
        check_agent_branch(
            principal,
            &route,
            call.channel,
            self.handle.branches.as_deref(),
            (inv.command.as_str(), self.handle.journal.as_ref()),
        )?;
        let branch = route.branch.as_str().to_string();

        let acted = ctx.has_acted_outside();
        let idempotency = match self.known(inv, &branch, entry_params, idem_kind) {
            Ok(Known::New(key)) => key,
            Ok(Known::Replay { entry, result, events }) => return Ok(GuardOutcome::Replay { entry, result, events }),
            // Another command has taken the key since the lookup before `ahead`. The deed is recorded
            // without it.
            Err(BusError::IdempotencyMismatch(..)) if acted => None,
            Err(e) => return Err(e),
        };
        let (head, create_agent_branch) = self.base(&route, call.channel)?;
        // What a command has done ahead is recorded wherever the branch is now (D-093, 8).
        if !acted {
            check_expected_head(&branch, inv.expected_head, head)?;
        }
        let seen = call.view.head();
        if seen != head && !acted {
            // The state of the branch that a new one leaves is at its newest entry, also if that is the
            // header of a session.
            let at = match &create_agent_branch {
                Some(create) => self.handle.resolve_branch_head(create.fork_from_branch.as_str())?,
                None => head,
            };
            if seen != at {
                return Err(BusError::Conflict(
                    ConflictReason::HeadMoved,
                    Detail::new(&format!("the call's state is at {seen}, branch {branch} is at {at}")),
                ));
            }
        }
        let coedited = route.coedited;
        Ok(GuardOutcome::Proceed(Box::new(Target {
            route,
            branch,
            head,
            coedited,
            create_agent_branch,
            idempotency,
            reservation,
            ticket,
        })))
    }

    /// Looks the idempotency key of the call up, if it has one.
    fn known(
        &self,
        inv: &Invocation,
        branch: &str,
        entry_params: &CValue,
        idem_kind: IdempotencyKind<'_>,
    ) -> Result<Known, BusError> {
        let Some(key) = inv.idempotency_key.as_deref() else { return Ok(Known::New(None)) };
        validate_idempotency_key(key)?;
        let req_args = match idem_kind {
            IdempotencyKind::Run => args_digest(&inv.command, entry_params)?,
            IdempotencyKind::RunApproved { request, .. } => approval_args_digest(&inv.command, entry_params, request)?,
            IdempotencyKind::File { .. } => filing_args_digest(&inv.command, entry_params)?,
        };
        Ok(match self.handle.check_idempotency(branch, key, req_args, idem_kind)? {
            IdempotencyDecision::Replay { entry, result, events } => Known::Replay { entry, result, events },
            IdempotencyDecision::Proceed => Known::New(Some((key.to_string(), req_args))),
        })
    }

    /// The head that a call on `route` starts from: that of its branch, or where a branch that it has to
    /// make for an agent leaves its source.
    fn base(
        &self,
        route: &RouteTarget,
        channel: &dyn Channel,
    ) -> Result<(Digest, Option<PendingAgentCreate>), BusError> {
        let branch = route.branch.as_str();
        match (self.handle.journal.branch_head(branch)?, &route.create_agent_branch) {
            (Some(head), _) => Ok((head, None)),
            (None, None) => Ok((self.handle.resolve_branch_head(branch)?, None)),
            (None, Some((client, n))) => {
                let fork_from_branch = match self.handle.router.fork_source(channel)? {
                    Some(b) => b,
                    None => BranchName::parse(MAIN).map_err(|e| branch_error_to_bus(&e))?,
                };
                let fork_from = self.handle.fork_head(fork_from_branch.as_str())?;
                let create = PendingAgentCreate { client: client.clone(), number: *n, fork_from_branch, fork_from };
                Ok((fork_from, Some(create)))
            }
        }
    }

    /// Runs `write`, which appends an entry past the pipeline, while no call writes to `branch` and none
    /// commits. It gets the time for the entry, which is not before that of any other.
    pub(crate) fn alone_on<T>(
        &self,
        branch: &BranchName,
        write: impl FnOnce(EntryTime) -> Result<T, BusError>,
    ) -> Result<T, BusError> {
        let _ticket = self.handle.sync.branch_locks.acquire(branch)?;
        let _lock = self.handle.sync.commit_lock.lock().map_err(|_| invariant("the commit lock is poisoned"))?;
        self.handle.refuse_if_poisoned()?;
        write(self.handle.env.now())
    }

    /// Refuses a request whose own parameters rule it out: they name something that does not exist, do not fit, or are
    /// in conflict with what there is, such as another digest. They never change. The command makes its dry run for
    /// this, for the one who asks, on the state that the one who asks sees and on the state that a person decides on
    /// ([`Bus::set_decision_state`]): what one of them has is there. No other error is a reason: that the one who asks
    /// may not do it is why there is a request, and what still has to happen first, such as an adoption, a person can
    /// do. The approval checks everything again.
    fn can_be_approved(
        &self,
        call: &Call<'_>,
        inv: &Invocation,
        principal: &Principal,
        (resolved, validated): (&crate::Resolved, &Validated),
        branch: &str,
    ) -> Result<(), BusError> {
        if !self.checked_before_filing.contains(&inv.command) {
            return Ok(());
        }
        let look = |view: &dyn StateView, branch: Option<&str>, review| {
            let ctx = HandlerCtx::derive(call.sessions, call.channel, self.handle.env.seed(), call.channel.cancel())?
                .with_review_branch(review)
                .with_commit_branch(branch)
                .for_request();
            let ran = run_stage_with_permits(
                &self.handle.handlers,
                inv.command.as_str(),
                resolved.def(),
                view,
                validated.params(),
                &ctx,
                true,
                None,
                &Cell::new(false),
                &self.handle.table,
            );
            match ran {
                Err(
                    e @ (BusError::NotFound(..)
                    | BusError::Validation(..)
                    | BusError::Conflict(..)
                    | BusError::Cancelled(..)),
                ) => Err(e),
                Ok(_) | Err(_) => Ok(()),
            }
        };
        let review = match principal.kind() {
            PrincipalKind::Agent => self.handle.router.review_branch(call.channel)?,
            _ => None,
        };
        let refused = match look(call.view, Some(branch), review) {
            Err(e) if !matches!(e, BusError::Cancelled(..)) => e,
            done => return done,
        };
        match &self.decision_state {
            Some(state) => look(state.view()?.as_ref(), None, None).map_err(|e| match e {
                BusError::Cancelled(..) => e,
                // The state that the one who asks knows.
                _ => refused,
            }),
            None => Err(refused),
        }
    }

    /// REQ-003: a pending request instead of the command. A dry run stops after the route
    /// stage, so it reports the same route refusal or conflict a real filing would.
    fn file(
        &self,
        call: &Call<'_>,
        inv: &Invocation,
        principal: &Principal,
        filing: &Filing,
        (resolved, validated): (&crate::Resolved, &Validated),
        at: &Cell<Option<Stage>>,
    ) -> Result<CommandResult, BusError> {
        self.enter(at, Stage::Route)?;
        let route_target = self.handle.router.route_request(principal, call.channel, self.handle.journal.as_ref())?;
        let reservation = TentativeReservationGuard::new(self.handle.router.as_ref(), call.channel, &route_target);
        check_agent_branch(
            principal,
            &route_target,
            call.channel,
            self.handle.branches.as_deref(),
            (inv.command.as_str(), self.handle.journal.as_ref()),
        )?;
        let mut target = match self.guard(
            call,
            inv,
            principal,
            route_target,
            reservation,
            validated.entry_params(),
            IdempotencyKind::File {
                command_name: filing.command().name(),
                command_major: filing.command().major(),
                params_commitment: filing.params_commitment(),
            },
            &HandlerCtx::derive(call.sessions, call.channel, 0, call.channel.cancel())?,
        )? {
            GuardOutcome::Proceed(t) => t,
            GuardOutcome::Replay { entry, result, events } => {
                self.handle.refuse_if_poisoned()?;
                let request_id = extract_filed_request_id(result.as_ref(), &events)?;
                if inv.dry_run {
                    return Ok(CommandResult::WouldFile { command: filing.command().clone() });
                }
                return Ok(CommandResult::Pending { request_id, entry });
            }
        };
        self.handle.refuse_if_poisoned()?;
        self.can_be_approved(call, inv, principal, (resolved, validated), target.branch.as_str())?;
        if inv.dry_run {
            return Ok(CommandResult::WouldFile { command: filing.command().clone() });
        }
        self.enter(at, Stage::Commit)?;
        self.handle.refuse_if_poisoned()?;
        if call.channel.cancel().is_cancelled() {
            let detail = Detail::new("cancel requested before the request was filed");
            return Err(BusError::Cancelled(crate::error::CancelledReason::Requested, detail));
        }
        let id = self.handle.env.request_id()?;
        let ctx = RecordContext {
            stream: self.handle.stream.to_string(),
            branch: target.branch.clone(),
            manifests: self.handle.manifests,
        };
        let mut sink = FilingSink {
            bus: self,
            target: &mut target,
            principal,
            channel: call.channel,
            request_id: id,
            entry: None,
        };
        filing.commit(id, call.view, unset_time(), &ctx, &mut sink)?;
        let entry = sink.entry.ok_or_else(|| invariant("the filing appended no entry"))?;
        Ok(CommandResult::Pending { request_id: id, entry })
    }

    /// Synchronous commit delegating to [`BusHandle::commit_common`].
    fn commit(
        &self,
        target: &mut Target<'_, '_>,
        (principal, reserved, deed): (&Principal, Option<&RecordedSalts>, Deed<'_>),
        channel: &dyn Channel,
        draft: EntryDraft,
        events: &mut Vec<Event>,
        result: Option<&CValue>,
    ) -> Result<EntryHash, BusError> {
        let agent_sid = if principal.kind() == PrincipalKind::Agent
            && target.route.branch.owner() != Owner::Agent
            && target.coedited
        {
            branch_session_id(channel.session()).ok()
        } else {
            None
        };
        let route = &target.route;
        let branch = target.branch.as_str();
        let head = target.head;
        let coedited = target.coedited;
        let create = target.create_agent_branch.as_ref();
        let idem = target.idempotency.as_ref();
        let reservation = &mut target.reservation;
        let mut confirm = || reservation.confirm();
        let entry = self.handle.commit_common(
            reserved,
            deed,
            route,
            branch,
            head,
            coedited,
            create,
            idem,
            principal,
            agent_sid.as_ref(),
            draft,
            events,
            result,
            &mut confirm,
        )?;
        if let Some((source, head)) = promote::source_branch(events) {
            // With later commits on it that nobody promoted, the branch stays in use.
            if self.handle.journal.branch_head(source.as_str()).ok().flatten() == Some(head) {
                self.handle.router.promoted(&source);
            }
        }
        Ok(entry)
    }

    /// REQ-009: validate, precondition, handler and effects check of each command against
    /// `view`, as the `system` principal, committing nothing. Any other principal is
    /// `policy/system_only`; network-permitting classes (`X1`, `I1`, `D1`) are refused with
    /// `policy/class_forbidden`; handlers see `ExecCaps::dry_run() == true` and zero permits,
    /// and any returned prepared file is discarded and refused with `internal/invariant_violated`.
    pub fn run_handlers_as_system(
        &self,
        sessions: &SessionTable,
        channel: &dyn Channel,
        calls: &[SystemCall],
        view: &dyn StateView,
        roots: &dyn PredContext,
    ) -> Result<Vec<CheckedEvents>, BusError> {
        let principal = sessions.derive_principal(channel)?;
        if principal.kind() != PrincipalKind::System {
            return Err(BusError::Policy(
                PolicyReason::SystemOnly,
                Detail::new(&format!(
                    "run_handlers_as_system is for the system principal; caller is {}",
                    principal.kind().as_str()
                )),
            ));
        }
        let ctx = HandlerCtx::derive(sessions, channel, self.handle.env.seed(), channel.cancel())?;
        let caps = ExecCaps::new(true, None, None);
        let mut out = Vec::with_capacity(calls.len());
        for c in calls {
            ctx.cancel().check("cancel requested between two commands")?;
            let resolved = self.handle.table.resolve_id(&c.command, &principal)?;
            if permits_network(resolved.def().side_effect) {
                return Err(BusError::Policy(
                    PolicyReason::ClassForbidden,
                    Detail::new(&format!(
                        "run_handlers_as_system forbids network class {}",
                        resolved.def().side_effect.as_str()
                    )),
                ));
            }
            let validated = resolved.validate_value(&c.params, view).map_err(BusError::from)?;
            resolved.check_preconditions(validated.params(), roots)?;
            let ran =
                run_stage_extended(&self.handle.handlers, c.command.as_str(), view, validated.params(), &ctx, &caps)?;
            let CheckedOutcome { checked, result, prepared: raw_prepared } = ran.check(&ctx)?;
            let prepared = PreparedBatch::new(raw_prepared);
            if !prepared.is_empty() {
                return Err(invariant("run_handlers_as_system cannot commit or place prepared files"));
            }
            if let Some(ref val) = result {
                resolved.validate_result(val)?;
            }
            out.push(checked);
        }
        Ok(out)
    }
}

/// Commits the one entry of a [`Filing`] through the commit stage.
struct FilingSink<'b, 'r, 'c> {
    bus: &'b Bus,
    target: &'b mut Target<'r, 'c>,
    principal: &'b Principal,
    channel: &'c dyn Channel,
    request_id: RequestId,
    entry: Option<EntryHash>,
}

impl JournalAppend for FilingSink<'_, '_, '_> {
    fn append(&mut self, draft: &EntryDraft) -> Result<(), BusError> {
        if self.entry.is_some() {
            return Err(invariant("a filing appends exactly one entry"));
        }
        let mut draft = draft.clone();
        let DraftBody::Command(c) = &mut draft.body else {
            return Err(invariant("a filing is a command entry"));
        };
        let mut events = c.events.iter().map(|v| Event::from_value(v.clone())).collect::<Result<Vec<_>, BusError>>()?;
        if let Some(ref create) = self.target.create_agent_branch {
            let created = self.bus.handle.plan_lazy_branch_event(create)?;
            let mut sources = vec![EventSource::Handler; events.len()];
            events.insert(0, created.clone());
            sources.insert(0, EventSource::BusRoute);
            c.events.insert(0, created.to_value());
            c.event_sources = sources;
        }
        let record = CallRecord::default();
        record.observe([(REQUEST_ID_KIND, CValue::Str(self.request_id.to_string()))])?;
        c.replay = self.bus.handle.replay_record(&record, self.principal.channel())?;
        draft.agent_coedited = self.target.coedited;
        let filed_result =
            CValue::Obj(BTreeMap::from([("request_id".to_string(), CValue::Str(self.request_id.to_string()))]));
        let hash = self.bus.commit(
            self.target,
            (
                self.principal,
                None,
                Deed { cancel: Some(&self.channel.cancel()), acted: false, landed: &Cell::default() },
            ),
            self.channel,
            draft,
            &mut events,
            Some(&filed_result),
        )?;
        self.entry = Some(hash);
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn req_id(tail: u8) -> RequestId {
        RequestId::parse(&format!("01900000-0000-7000-8000-0000000000{tail:02x}")).unwrap()
    }

    #[test]
    fn extract_filed_request_id_reads_request_field_and_requires_event() {
        let id1 = req_id(1);
        let id2 = req_id(2);
        let filed_ev = Event::new(
            EventType::new(REQUEST_FILED).unwrap(),
            CValue::Obj(BTreeMap::from([("request".to_string(), CValue::Str(id1.to_string()))])),
        );
        // Reads from RequestFiled.body["request"] even when result_json is None.
        assert_eq!(extract_filed_request_id(None, std::slice::from_ref(&filed_ev)).unwrap(), id1);

        // Matching result_json["request_id"] succeeds.
        let res1 = CValue::Obj(BTreeMap::from([("request_id".to_string(), CValue::Str(id1.to_string()))]));
        assert_eq!(extract_filed_request_id(Some(&res1), std::slice::from_ref(&filed_ev)).unwrap(), id1);

        // Missing RequestFiled event fails closed even when result_json has a valid UUID "request_id".
        let other_ev = Event::new(EventType::new("TestWritten").unwrap(), CValue::Obj(BTreeMap::new()));
        let err = extract_filed_request_id(Some(&res1), &[other_ev]).unwrap_err();
        assert_eq!((err.code().as_str(), err.reason()), ("internal", "invariant_violated"));

        // Mismatched result_json["request_id"] vs RequestFiled.body["request"] fails closed.
        let res2 = CValue::Obj(BTreeMap::from([("request_id".to_string(), CValue::Str(id2.to_string()))]));
        let err = extract_filed_request_id(Some(&res2), std::slice::from_ref(&filed_ev)).unwrap_err();
        assert_eq!((err.code().as_str(), err.reason()), ("internal", "invariant_violated"));

        // Old dead key "request_id" inside RequestFiled body without "request" fails closed.
        let dead_ev = Event::new(
            EventType::new(REQUEST_FILED).unwrap(),
            CValue::Obj(BTreeMap::from([("request_id".to_string(), CValue::Str(id1.to_string()))])),
        );
        let err = extract_filed_request_id(None, &[dead_ev]).unwrap_err();
        assert_eq!((err.code().as_str(), err.reason()), ("internal", "invariant_violated"));
    }

    #[test]
    fn extract_filed_request_id_rejects_malformed_result_json() {
        let id1 = req_id(1);
        let filed_ev = Event::new(
            EventType::new(REQUEST_FILED).unwrap(),
            CValue::Obj(BTreeMap::from([("request".to_string(), CValue::Str(id1.to_string()))])),
        );
        // Positive controls: `None` (`result_json = NULL`) and exact 1-key `{"request_id": id1}`.
        assert_eq!(extract_filed_request_id(None, std::slice::from_ref(&filed_ev)).unwrap(), id1);
        let ok_res = CValue::Obj(BTreeMap::from([("request_id".to_string(), CValue::Str(id1.to_string()))]));
        assert_eq!(extract_filed_request_id(Some(&ok_res), std::slice::from_ref(&filed_ev)).unwrap(), id1);

        let malformed_results = [
            // Exact Probe 2c shape (`{"request_id": 123}` as Num and I64).
            CValue::Obj(BTreeMap::from([("request_id".to_string(), CValue::Num(123.0))])),
            CValue::Obj(BTreeMap::from([("request_id".to_string(), CValue::I64(123))])),
            // Non-object JSON values.
            CValue::Null,
            CValue::Bool(true),
            CValue::Num(123.0),
            CValue::Str(id1.to_string()),
            CValue::Arr(Vec::new()),
            // Empty object and wrong single key.
            CValue::Obj(BTreeMap::new()),
            CValue::Obj(BTreeMap::from([("other".to_string(), CValue::Str(id1.to_string()))])),
            // Extra key alongside valid request_id.
            CValue::Obj(BTreeMap::from([
                ("extra".to_string(), CValue::Bool(true)),
                ("request_id".to_string(), CValue::Str(id1.to_string())),
            ])),
            // Invalid UUID string.
            CValue::Obj(BTreeMap::from([("request_id".to_string(), CValue::Str("not-a-uuid".to_string()))])),
        ];
        for bad in &malformed_results {
            let err = extract_filed_request_id(Some(bad), std::slice::from_ref(&filed_ev)).unwrap_err();
            assert_eq!(
                (err.code().as_str(), err.reason()),
                ("internal", "invariant_violated"),
                "expected invariant_violated for {bad:?}, got {err}"
            );
        }

        // Multiple RequestFiled events fail closed.
        let err = extract_filed_request_id(Some(&ok_res), &[filed_ev.clone(), filed_ev]).unwrap_err();
        assert_eq!((err.code().as_str(), err.reason()), ("internal", "invariant_violated"));
    }

    #[test]
    fn validate_replay_kind_enforces_approved_request_id_and_event_bindings() {
        let r1 = req_id(1);
        let r3 = req_id(3);
        let pc1 = TypesDigest::from_bytes([0x11; 32]);
        let pc2 = TypesDigest::from_bytes([0x22; 32]);

        let make_req_ev = |ty: &str, req: RequestId, cmd: &str, pc: TypesDigest| {
            Event::new(
                EventType::new(ty).unwrap(),
                CValue::Obj(BTreeMap::from([
                    ("command".to_string(), CValue::Str(cmd.to_string())),
                    ("params_commitment".to_string(), CValue::Str(pc.as_str().to_string())),
                    ("request".to_string(), CValue::Str(req.to_string())),
                ])),
            )
        };
        let written = Event::new(EventType::new("TestWritten").unwrap(), CValue::Obj(BTreeMap::new()));
        let branch_created =
            Event::new(EventType::new(fid_journal::branch::BRANCH_CREATED).unwrap(), CValue::Obj(BTreeMap::new()));
        let app_r1 = make_req_ev(REQUEST_APPROVED, r1, "test.request@1", pc1);
        let app_r3 = make_req_ev(REQUEST_APPROVED, r3, "test.request@1", pc1);
        let filed_r1 = make_req_ev(REQUEST_FILED, r1, "test.request@1", pc1);
        let filed_res1 = CValue::Obj(BTreeMap::from([("request_id".to_string(), CValue::Str(r1.to_string()))]));

        let assert_inv = |res: Result<(), BusError>, ctx: &str| {
            let err = res.expect_err(ctx);
            assert_eq!(
                (err.code().as_str(), err.reason()),
                ("internal", "invariant_violated"),
                "{ctx}: unexpected error {err}"
            );
        };

        // --- RunApproved ---
        let kind_app_r1 = IdempotencyKind::RunApproved {
            request: r1,
            command_name: "test.request",
            command_major: 1,
            params_commitment: pc1,
        };
        let kind_app_r3 = IdempotencyKind::RunApproved {
            request: r3,
            command_name: "test.request",
            command_major: 1,
            params_commitment: pc1,
        };
        validate_replay_kind(kind_app_r1, None, &[written.clone(), app_r1.clone()]).unwrap();
        // Leading-zero major formatting ("test.request@01") normalizes cleanly to ("test.request", 1).
        let app_r1_lz = make_req_ev(REQUEST_APPROVED, r1, "test.request@01", pc1);
        validate_replay_kind(kind_app_r1, None, &[written.clone(), app_r1_lz]).unwrap();

        // Probe 2f: RequestApproved(r1) MUST fail when expected_req = r3.
        assert_inv(
            validate_replay_kind(kind_app_r3, None, &[written.clone(), app_r1.clone()]),
            "Probe 2f: mismatched approved request id",
        );
        // 0 RequestApproved events.
        assert_inv(validate_replay_kind(kind_app_r1, None, std::slice::from_ref(&written)), "missing RequestApproved");
        // 2 RequestApproved events (same or distinct request ids).
        assert_inv(
            validate_replay_kind(kind_app_r1, None, &[app_r1.clone(), app_r1.clone()]),
            "duplicate RequestApproved (same id)",
        );
        assert_inv(
            validate_replay_kind(kind_app_r1, None, &[app_r1.clone(), app_r3.clone()]),
            "duplicate RequestApproved (distinct ids)",
        );
        // Malformed RequestApproved body / request field.
        let bad_app_events = [
            Event::new(EventType::new(REQUEST_APPROVED).unwrap(), CValue::Arr(Vec::new())),
            Event::new(
                EventType::new(REQUEST_APPROVED).unwrap(),
                CValue::Obj(BTreeMap::from([
                    ("command".to_string(), CValue::Str("test.request@1".to_string())),
                    ("params_commitment".to_string(), CValue::Str(pc1.as_str().to_string())),
                ])),
            ),
            Event::new(
                EventType::new(REQUEST_APPROVED).unwrap(),
                CValue::Obj(BTreeMap::from([
                    ("command".to_string(), CValue::Str("test.request@1".to_string())),
                    ("params_commitment".to_string(), CValue::Str(pc1.as_str().to_string())),
                    ("request".to_string(), CValue::Num(123.0)),
                ])),
            ),
            Event::new(
                EventType::new(REQUEST_APPROVED).unwrap(),
                CValue::Obj(BTreeMap::from([
                    ("command".to_string(), CValue::Str("test.request@1".to_string())),
                    ("params_commitment".to_string(), CValue::Str(pc1.as_str().to_string())),
                    ("request".to_string(), CValue::Str("not-a-uuid".to_string())),
                ])),
            ),
            make_req_ev(REQUEST_APPROVED, r1, "other.cmd@1", pc1),
            make_req_ev(REQUEST_APPROVED, r1, "test.request@2", pc1),
            make_req_ev(REQUEST_APPROVED, r1, "not-a-command", pc1),
            make_req_ev(REQUEST_APPROVED, r1, "test.request@1", pc2),
        ];
        for ev in &bad_app_events {
            assert_inv(validate_replay_kind(kind_app_r1, None, std::slice::from_ref(ev)), "bad RequestApproved event");
        }
        // Stray RequestFiled alongside RequestApproved.
        assert_inv(
            validate_replay_kind(kind_app_r1, None, &[filed_r1.clone(), app_r1.clone()]),
            "RunApproved with stray RequestFiled",
        );

        // --- File ---
        let kind_file =
            IdempotencyKind::File { command_name: "test.request", command_major: 1, params_commitment: pc1 };
        validate_replay_kind(kind_file, Some(&filed_res1), std::slice::from_ref(&filed_r1)).unwrap();
        validate_replay_kind(kind_file, None, std::slice::from_ref(&filed_r1)).unwrap();
        validate_replay_kind(kind_file, Some(&filed_res1), &[branch_created.clone(), filed_r1.clone()]).unwrap();
        validate_replay_kind(kind_file, None, &[branch_created, filed_r1.clone()]).unwrap();

        // Gap #2A: File entry carrying RequestApproved MUST fail closed.
        assert_inv(
            validate_replay_kind(kind_file, Some(&filed_res1), &[filed_r1.clone(), app_r1.clone()]),
            "Gap #2A: File with RequestApproved",
        );
        // Probe 2c: malformed result_json on File.
        let bad_res_num = CValue::Obj(BTreeMap::from([("request_id".to_string(), CValue::Num(123.0))]));
        assert_inv(
            validate_replay_kind(kind_file, Some(&bad_res_num), std::slice::from_ref(&filed_r1)),
            "Probe 2c: File result_json {request_id: 123}",
        );
        assert_inv(
            validate_replay_kind(kind_file, Some(&CValue::Num(123.0)), std::slice::from_ref(&filed_r1)),
            "Probe 2c: File result_json non-object",
        );
        // Gap #2B (Probe 2g): mismatched command or params_commitment on File.
        assert_inv(
            validate_replay_kind(kind_file, Some(&filed_res1), &[make_req_ev(REQUEST_FILED, r1, "other.cmd@1", pc1)]),
            "Probe 2g: File mismatched command name",
        );
        assert_inv(
            validate_replay_kind(
                kind_file,
                Some(&filed_res1),
                &[make_req_ev(REQUEST_FILED, r1, "test.request@2", pc1)],
            ),
            "Probe 2g: File mismatched command major",
        );
        assert_inv(
            validate_replay_kind(
                kind_file,
                Some(&filed_res1),
                &[make_req_ev(REQUEST_FILED, r1, "test.request@1", pc2)],
            ),
            "Probe 2g: File mismatched params_commitment",
        );

        // --- Run ---
        validate_replay_kind(IdempotencyKind::Run, None, std::slice::from_ref(&written)).unwrap();
        assert_inv(
            validate_replay_kind(IdempotencyKind::Run, None, &[written.clone(), filed_r1]),
            "Run with RequestFiled",
        );
        assert_inv(validate_replay_kind(IdempotencyKind::Run, None, &[written, app_r1]), "Run with RequestApproved");
    }

    #[test]
    fn idempotency_args_digests_domain_separate_run_file_and_approvals() {
        let cmd = CommandId::parse("test.request@1").unwrap();
        let params = CValue::Obj(BTreeMap::from([("target".to_string(), CValue::Str("bore-1".to_string()))]));
        let r1 = req_id(1);
        let r2 = req_id(2);

        let d_run = args_digest(&cmd, &params).unwrap();
        let d_file = filing_args_digest(&cmd, &params).unwrap();
        let d_app1 = approval_args_digest(&cmd, &params, r1).unwrap();
        let d_app2 = approval_args_digest(&cmd, &params, r2).unwrap();

        assert_ne!(d_run, d_file);
        assert_ne!(d_run, d_app1);
        assert_ne!(d_file, d_app1);
        assert_ne!(d_app1, d_app2);
    }
}
