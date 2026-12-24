//! Runs a recorded command again, for a replay (decision D-107, `CORE.RPL.EXEC.REPORT` REQ-013).
//!
//! A replay has nobody to ask, and an entry may say that a person or an agent made it. [`RecordedRun`] runs its
//! command with the kind of principal that the entry names. It checks a calculation: not who made the
//! entry, and not that a person confirmed anything.
//!
//! What keeps that from being mistaken for a person is what the type cannot do. It has a journal that
//! keeps the finished entry to itself and appends nothing, no permit for a network, no port and no
//! session that anybody else could use. It returns events, outputs and decisions, but no context, no
//! principal and no salts. [`RecordedRun::draft`] gives a draft, for a promotion only (D-126), which the
//! commit stage takes as part of one or not at all. The handlers that it is made with do get a context, as on any bus;
//! nothing takes one back. Files that a command has prepared are discarded.
//!
//! This protects against our own mistakes. It stops nobody who has these crates: a journal takes a
//! draft that says `human` from whoever appends it.
//!
//! Only the replay module of `fid-compose` may use this module. The test
//! `only_the_replay_uses_recorded_run` there searches the workspace for its name.
//!
//! A run cannot be given to a port:
//!
#![doc = "```compile_fail"]
#![doc = include_str!("../tests/compile_fail/recorded_run_port.rs")]
#![doc = "```"]
//!
//! Control:
//!
#![doc = "```"]
#![doc = include_str!("../tests/compile_fail/recorded_run_port_control.rs")]
#![doc = "```"]

use crate::error::{BusError, Detail, InternalReason};
use crate::handler::{CancelToken, HandlerSet, StateView};
use crate::pipeline::{
    AppendFailure, AppendOutcome, Bus, BusEnv, BusParts, Call, Invocation, OutputSource, RecordJournal,
    CHANNEL_CONTEXT, RUN_RECORDS,
};
use crate::policy::class::authorise_class;
use crate::policy::projection::{params_commitment, RequestId, REQUEST_APPROVED};
use crate::principal::{
    Channel, ChannelKind, ClientId, Identity, OsUser, PrincipalId, PrincipalRef, SessionId, SessionKey, SessionTable,
};
use crate::route::{is_promotion, BranchState, SessionRouter};
use crate::validate::CommandTable;
use fid_canon::{CValue, Digest};
use fid_journal::append::{AppendRequest, EntryHash};
use fid_journal::branch::{BranchName, Owner};
use fid_journal::stream::Streams;
use fid_journal::{
    build, DraftBody, EntryDraft, EntryTime, EventSource, Field, HeaderBody, Manifests, OutputDigest, ReplayRecord,
    VerifiedEntry, R1_RESULT_TAG,
};
use fid_registry::{FsEffect, PredContext};
use fid_types::{CommandId, PrincipalKind, SideEffect};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// The project as it was when the command ran.
pub trait RecordedState: Send + Sync {
    /// The last entry before that of the command, as [`RecordJournal::tail`].
    fn tail(&self) -> Result<Option<(u64, Digest)>, BusError>;
    /// The last entry on `branch` then, as [`RecordJournal::branch_head`].
    fn branch_head(&self, branch: &str) -> Result<Option<Digest>, BusError>;
    /// What the command sees of the project.
    #[allow(clippy::type_complexity)]
    fn inputs(&self) -> Result<(Box<dyn StateView>, Box<dyn PredContext>), BusError>;
}

/// The parts of a [`RecordedRun`]. There is no journal among them.
pub struct RecordedRunParts {
    pub table: Arc<CommandTable>,
    pub handlers: HandlerSet,
    pub state: Arc<dyn RecordedState>,
    pub outputs: Arc<dyn OutputSource>,
    pub branches: Arc<dyn BranchState>,
    /// The activity log of a bus; nothing here writes to it.
    pub streams: Streams,
    /// The record stream.
    pub stream: String,
    /// The branch that the entries are on.
    pub branch: BranchName,
    /// The manifests of this program.
    pub manifests: Manifests,
}

/// Why a command was not run, or gave no entry.
#[derive(Debug, Clone, PartialEq)]
pub enum NotRun {
    /// No replay runs such a command, for the reason given.
    Never(String),
    /// By the registry and the matrix of rights of this program, the principal that the entry names cannot
    /// run the command.
    NotAllowed(String),
    /// Another rule of this program refused the call. Nothing in the entry says which rules there were
    /// then, so it says nothing about the entry.
    Refused(String),
    /// The command failed, although its entry says that it succeeded.
    Failed(BusError),
    /// The command gave nothing to append.
    NoEntry,
    /// The replay was cancelled while the command ran, which says nothing about the entry.
    Cancelled,
}

/// What a command gave. It is no entry and cannot be made one.
#[derive(Debug, Clone, PartialEq)]
pub struct Rerun {
    /// The events, in the form of an entry.
    pub events: Vec<CValue>,
    pub outputs: Vec<OutputDigest>,
    pub decisions: Vec<String>,
    /// The members of the header that differ if the entry is built again with the time, the manifests
    /// and the replay record of the recording. If there is none, its hash is the recorded one.
    pub differs: Vec<String>,
}

/// Runs recorded commands again (module docs).
pub struct RecordedRun {
    bus: Bus,
    table: Arc<CommandTable>,
    state: Arc<dyn RecordedState>,
    capture: Arc<Capture>,
    env: Arc<Env>,
    sessions: SessionTable,
    key: SessionKey,
    router: Arc<SessionRouter>,
}

impl fmt::Debug for RecordedRun {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RecordedRun").finish_non_exhaustive()
    }
}

fn invariant(why: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(why))
}

/// Keeps what a command would append.
struct Capture {
    state: Arc<dyn RecordedState>,
    taken: Mutex<Option<EntryDraft>>,
}

impl Capture {
    fn take(&self) -> Result<Option<EntryDraft>, BusError> {
        Ok(self.taken.lock().map_err(|_| invariant("a lock of the replay is poisoned"))?.take())
    }
}

impl RecordJournal for Capture {
    fn tail(&self) -> Result<Option<(u64, Digest)>, BusError> {
        self.state.tail()
    }

    fn branch_head(&self, branch: &str) -> Result<Option<Digest>, BusError> {
        self.state.branch_head(branch)
    }

    fn append(&self, req: AppendRequest) -> Result<EntryHash, AppendFailure> {
        if let Ok(mut taken) = self.taken.lock() {
            *taken = Some(req.draft);
        }
        Err(AppendFailure { error: invariant("a replay appends nothing"), outcome: AppendOutcome::NotAppended })
    }
}

/// The seed is the recorded one. The time goes into nothing that is compared: what a handler puts in an
/// event comes from its observations.
#[derive(Default)]
struct Env {
    seed: AtomicU64,
    /// The command would have been filed as a request.
    asked: AtomicBool,
}

impl BusEnv for Env {
    fn now(&self) -> EntryTime {
        EntryTime { utc: "1970-01-01T00:00:00Z".to_string(), mono_ns: 0, sync: "none".to_string() }
    }

    fn seed(&self) -> u64 {
        self.seed.load(Ordering::SeqCst)
    }

    fn request_id(&self) -> Result<RequestId, BusError> {
        self.asked.store(true, Ordering::SeqCst);
        Err(invariant("a replay files no request"))
    }
}

/// The channel of a recorded call. A person is on the one whose calls are a person's without a
/// confirmation, so nothing here claims to have one. If the entry says that it came through the window of the app, the
/// call has the rights that it had there ([`Principal::rights`]).
///
/// [`Principal::rights`]: crate::principal::Principal::rights
struct Recorded<'a> {
    kind: ChannelKind,
    claimed: bool,
    identity: Identity,
    key: &'a SessionKey,
    cancel: &'a CancelToken,
}

impl Channel for Recorded<'_> {
    fn kind(&self) -> ChannelKind {
        self.kind
    }

    fn claims_person(&self) -> bool {
        self.claimed
    }

    fn authenticated_identity(&self) -> Option<Identity> {
        Some(self.identity.clone())
    }

    fn session(&self) -> &SessionKey {
        self.key
    }

    fn cancel(&self) -> CancelToken {
        self.cancel.clone()
    }
}

/// The event with which the bus closed a request when `entry` was made. That somebody approved is a decision and
/// not calculated again. What the event says of the entry has to be true: its command, its parameters and its
/// principal. An event that says something else is left out, and so the entry differs.
fn approval(entry: &VerifiedEntry, command: &CommandId, args: &CValue) -> Result<Option<CValue>, NotRun> {
    let Some(CValue::Arr(events)) = entry.payload().values.get(&Field::Events) else { return Ok(None) };
    let commitment = params_commitment(args).map_err(NotRun::Failed)?;
    let own = entry.payload().values.get(&Field::Identity);
    let kind = entry.header().principal.kind.as_str();
    for (i, event) in events.iter().enumerate() {
        if entry.header().event_source(i).ok() != Some(EventSource::BusApproval) {
            continue;
        }
        let CValue::Obj(e) = event else { return Ok(None) };
        let Some(CValue::Obj(body)) = e.get("body") else { return Ok(None) };
        let text = |s: &str| CValue::Str(s.to_string());
        let holds = e.get("type") == Some(&text(REQUEST_APPROVED))
            && body.get("command") == Some(&text(command.as_str()))
            && body.get("params_commitment") == Some(&text(commitment.as_str()))
            && matches!(body.get("approved_by"), Some(CValue::Obj(by))
                if by.len() == 2 && by.get("id") == own && by.get("kind") == Some(&text(kind)));
        return Ok(holds.then(|| event.clone()));
    }
    Ok(None)
}

impl RecordedRun {
    pub fn new(parts: RecordedRunParts) -> Result<RecordedRun, BusError> {
        let RecordedRunParts { table, handlers, state, outputs, branches, streams, stream, branch, manifests } = parts;
        let capture = Arc::new(Capture { state: Arc::clone(&state), taken: Mutex::default() });
        let env = Arc::new(Env::default());
        let router = Arc::new(SessionRouter::with_branches(branch, Arc::clone(&branches)));
        let mut bus = Bus::new(BusParts {
            table: Arc::clone(&table),
            handlers,
            router: Arc::<SessionRouter>::clone(&router),
            journal: Arc::clone(&capture) as Arc<dyn RecordJournal>,
            streams,
            env: Arc::clone(&env) as Arc<dyn BusEnv>,
            stream,
            manifests,
        });
        bus.set_recorded();
        bus.set_branch_state(branches);
        bus.set_output_source(outputs);
        // The decisions of a command come with its record.
        bus.set_replay_context(BTreeMap::new());
        let mut sessions = SessionTable::new();
        let label = SessionId::new("replay").map_err(|e| invariant(&format!("session label: {e:?}")))?;
        let key = sessions.open_session(label)?;
        Ok(RecordedRun { bus, table, state, capture, env, sessions, key, router })
    }

    /// Runs the command of `entry`. `cancel` is the token of the replay. `made_on` is the branch on which the
    /// command ran first, for a promoted copy; it says which agent an agent was.
    pub fn command(
        &self,
        entry: &VerifiedEntry,
        made_on: Option<&BranchName>,
        cancel: &CancelToken,
    ) -> Result<Rerun, NotRun> {
        let (command, args) = recorded_call(entry)?;
        let approval = approval(entry, &command, args)?;
        let mut draft = self.made(entry, made_on, Vec::new(), cancel)?;
        let DraftBody::Command(made) = &mut draft.body else { return Err(NotRun::NoEntry) };
        if let Some(approval) = approval {
            if made.event_sources.is_empty() {
                made.event_sources = vec![EventSource::Handler; made.events.len()];
            }
            made.events.push(approval);
            made.event_sources.push(EventSource::BusApproval);
        }
        let decisions = made.replay.as_ref().map(|r| r.decisions.clone()).unwrap_or_default();
        made.replay = match entry.payload().values.get(&Field::Replay) {
            Some(record) => Some(Box::new(
                ReplayRecord::from_value(record).map_err(|e| NotRun::Never(format!("the replay record: {e}")))?,
            )),
            None => None,
        };
        // As an entry that was read holds them: a handler may give a number in another form.
        let events = canonical(&made.events).map_err(NotRun::Failed)?;
        let outputs = made.outputs.clone();
        Ok(Rerun { events, outputs, decisions, differs: differs(draft, entry)? })
    }

    /// Runs the command of `entry` on another state, for a promotion (D-126), and gives the entry that it would
    /// make there. It names whoever `entry` names, with the readings that it says were consulted and the
    /// reason, and has no place in a journal yet: a draft grants nothing. Its record has what the command decided
    /// and no observations, which the caller has to add.
    pub fn draft(
        &self,
        entry: &VerifiedEntry,
        made_on: Option<&BranchName>,
        cancel: &CancelToken,
    ) -> Result<EntryDraft, NotRun> {
        let readings = match &entry.header().body {
            HeaderBody::Command(c) => c.inputs.iter().filter(|i| i.tag == R1_RESULT_TAG).map(|i| i.digest).collect(),
            _ => Vec::new(),
        };
        let mut draft = self.made(entry, made_on, readings, cancel)?;
        if let Some(CValue::Str(reason)) = entry.payload().values.get(&Field::Reason) {
            draft.reason = Some(reason.clone());
        }
        let DraftBody::Command(made) = &mut draft.body else { return Err(NotRun::NoEntry) };
        made.events = canonical(&made.events).map_err(NotRun::Failed)?;
        Ok(draft)
    }

    fn made(
        &self,
        entry: &VerifiedEntry,
        made_on: Option<&BranchName>,
        readings: Vec<Digest>,
        cancel: &CancelToken,
    ) -> Result<EntryDraft, NotRun> {
        let (command, args) = recorded_call(entry)?;
        if let HeaderBody::Command(recorded) = &entry.header().body {
            self.env.seed.store(recorded.seed, Ordering::SeqCst);
        }
        let call = Invocation { consumed_r1: readings, ..Invocation::new(command, args.clone()) };
        self.run(entry, made_on, call, cancel)
    }

    /// Runs `command`, an undo or a redo, for the head move `entry`, and names the members of the header
    /// that differ. A head move holds no command, so the caller has to work it out; if it is another one,
    /// the head moves elsewhere.
    pub fn head_move(
        &self,
        entry: &VerifiedEntry,
        command: &CommandId,
        params: CValue,
        cancel: &CancelToken,
    ) -> Result<Vec<String>, NotRun> {
        let known = ["journal.undo@1", "journal.redo@1"].contains(&command.as_str());
        if !known || !matches!(entry.header().body, HeaderBody::HeadMove(_)) {
            return Err(NotRun::Never("the entry is no undo or redo".to_string()));
        }
        let draft = self.run(entry, None, Invocation::new(command.clone(), params), cancel)?;
        differs(draft, entry)
    }

    fn channel<'a>(&'a self, caller: Caller, cancel: &'a CancelToken) -> Recorded<'a> {
        let Caller { user, kind, agent, named, claimed } = caller;
        let account = PrincipalId::from(&user);
        let mut subject = Identity::new(account.clone());
        if let Some(name) = named {
            subject.subject = name;
            subject.acting_for = Some(PrincipalRef { kind: PrincipalKind::Human, id: account });
        }
        subject.os_user = Some(user);
        subject.client_id = agent.map(|(client, _)| client);
        Recorded { kind, claimed, identity: subject, key: &self.key, cancel }
    }

    /// Whether the kind of principal that `entry` names may run `command`, by the registry and the matrix of
    /// rights. Runs nothing.
    pub fn may(&self, entry: &VerifiedEntry, command: &CommandId) -> Result<(), NotRun> {
        let caller = caller(entry, None)?;
        let never = CancelToken::never();
        let principal = self.sessions.derive_principal(&self.channel(caller, &never)).map_err(NotRun::Failed)?;
        let resolved = self.table.resolve_id(command, &principal).map_err(NotRun::Failed)?;
        authorise_class(&principal, resolved.def()).map_err(|e| NotRun::NotAllowed(e.to_string()))
    }

    fn run(
        &self,
        entry: &VerifiedEntry,
        made_on: Option<&BranchName>,
        call_for: Invocation,
        cancel: &CancelToken,
    ) -> Result<EntryDraft, NotRun> {
        let caller = caller(entry, made_on)?;
        // The window of the app can name no path of the computer, so its exports are like those of a script.
        let (person, window) = (caller.kind == ChannelKind::Gui, caller.claimed);
        if let Some((_, branch)) = &caller.agent {
            self.router.assume_agent_branch(&self.key, branch.clone()).map_err(NotRun::Failed)?;
        }
        let channel = self.channel(caller, cancel);
        let principal = self.sessions.derive_principal(&channel).map_err(NotRun::Failed)?;
        let resolved = if RUN_RECORDS.contains(&call_for.command.as_str()) {
            self.table.resolve_for_host(&call_for.command, &principal)
        } else {
            self.table.resolve_id(&call_for.command, &principal)
        };
        let resolved = resolved.map_err(NotRun::Failed)?;
        let def = resolved.def();
        // Before anything of the command runs.
        if !matches!(def.side_effect, SideEffect::W1 | SideEffect::W2) {
            let class = def.side_effect.as_str();
            return Err(NotRun::Never(format!("a command of class {class} is never run again")));
        }
        if person && !window && def.fs_effect == FsEffect::WriteRoot {
            return Err(NotRun::Never("an export that a person made is never run again".to_string()));
        }
        authorise_class(&principal, def).map_err(|e| NotRun::NotAllowed(e.to_string()))?;

        self.capture.take().map_err(NotRun::Failed)?;
        self.env.asked.store(false, Ordering::SeqCst);
        let (view, roots) = self.state.inputs().map_err(NotRun::Failed)?;
        let call = Call { sessions: &self.sessions, channel: &channel, view: &*view, roots: &*roots };
        let mut call_for = call_for.clone();
        call_for.for_run = of_run(&call_for);
        let done = self.bus.execute_staged(&call, &call_for);
        if self.env.asked.load(Ordering::SeqCst) {
            return Err(NotRun::NotAllowed("the command could only have been filed as a request".to_string()));
        }
        match (self.capture.take().map_err(NotRun::Failed)?, done) {
            (Some(draft), _) => Ok(draft),
            // It may have failed because it was stopped, whatever it says.
            (None, _) if cancel.is_cancelled() => Err(NotRun::Cancelled),
            // Such as that only a person may give a path of the computer.
            (None, Err((_, e @ BusError::Policy(..)))) => Err(NotRun::Refused(e.to_string())),
            (None, Err((_, e))) => Err(NotRun::Failed(e)),
            (None, Ok(_)) => Err(NotRun::NoEntry),
        }
    }
}

/// The command of `entry` and its arguments.
fn recorded_call(entry: &VerifiedEntry) -> Result<(CommandId, &CValue), NotRun> {
    let HeaderBody::Command(recorded) = &entry.header().body else {
        return Err(NotRun::Never("the entry holds no command".to_string()));
    };
    let command = CommandId::parse(&format!("{}@{}", recorded.id, recorded.major));
    let command = command.map_err(|e| NotRun::Never(e.to_string()))?;
    let args = entry.payload().values.get(&Field::Args);
    Ok((command, args.ok_or_else(|| NotRun::Never("the arguments are not in the project".to_string()))?))
}

/// Whether only the host can have made this call, for a program run that it carried out ([`Invocation::for_run`]).
/// No other call makes a branch with such a name, so the name says it. The records of a run are its own commands.
fn of_run(inv: &Invocation) -> bool {
    if RUN_RECORDS.contains(&inv.command.as_str()) {
        return true;
    }
    let CValue::Obj(params) = &inv.params else { return false };
    inv.command.as_str() == "journal.create_branch@1"
        && matches!(params.get("name"), Some(CValue::Str(name)) if name.starts_with("run/"))
}

/// Who recorded an entry, and the kind of channel that stands for them.
struct Caller {
    user: OsUser,
    kind: ChannelKind,
    /// The name of an agent, as its branch has it, and that branch.
    agent: Option<(ClientId, BranchName)>,
    /// The agent as the principal, which works for `user` (D-072).
    named: Option<PrincipalId>,
    /// The entry names the window of the app as its channel.
    claimed: bool,
}

/// Whether `entry` says that its call came through the window of the app.
fn from_window(entry: &VerifiedEntry) -> bool {
    let Some(CValue::Obj(record)) = entry.payload().values.get(&Field::Replay) else { return false };
    let Some(CValue::Obj(context)) = record.get("context") else { return false };
    matches!(context.get(CHANNEL_CONTEXT), Some(CValue::Str(c)) if c == ChannelKind::Gui.as_str())
}

fn caller(entry: &VerifiedEntry, made_on: Option<&BranchName>) -> Result<Caller, NotRun> {
    let Some(CValue::Str(identity)) = entry.payload().values.get(&Field::Identity) else {
        return Err(NotRun::Never("who recorded the entry is not in the project".to_string()));
    };
    let user = OsUser::new(identity).map_err(|e| NotRun::Never(format!("the recorded identity: {e}")))?;
    match entry.header().principal.kind {
        PrincipalKind::Human => {
            Ok(Caller { user, kind: ChannelKind::Gui, agent: None, named: None, claimed: from_window(entry) })
        }
        PrincipalKind::Script => Ok(Caller { user, kind: ChannelKind::Cli, agent: None, named: None, claimed: false }),
        PrincipalKind::Agent => {
            let branch = made_on.map_or(entry.header().branch.as_str(), BranchName::as_str);
            let bad = |why: &str| NotRun::Never(format!("an agent on the branch {branch}: {why}"));
            // Such a session had a permission of a person that names it, and this one is another.
            let parsed = BranchName::parse(branch).ok().filter(|b| b.owner() == Owner::Agent);
            let parsed = parsed.ok_or_else(|| match entry.header().agent_coedited {
                true => bad("what a person let it write there is not replayed"),
                // It may promote what it did not make itself (D-072), and then no entry names its own branch.
                false if matches!(&entry.header().body, HeaderBody::Command(c) if is_promotion(&c.id)) => {
                    bad("the entry does not say on which branch the agent worked")
                }
                false => NotRun::Never(format!("an agent principal cannot have made an entry on the branch {branch}")),
            })?;
            let client = branch.split('/').nth(1).unwrap_or_default();
            let client = ClientId::new(client).map_err(|e| bad(&format!("{e:?}")))?;
            // An agent works for an account. An entry from before D-072 has the account only.
            let (user, named) = match entry.payload().values.get(&Field::OnBehalfOf) {
                None => (user, None),
                Some(CValue::Obj(o)) => match (o.get("kind"), o.get("id")) {
                    (Some(CValue::Str(kind)), Some(CValue::Str(id))) if kind == PrincipalKind::Human.as_str() => {
                        let name = PrincipalId::new(identity).map_err(|e| bad(&format!("{e:?}")))?;
                        (OsUser::new(id).map_err(|e| bad(&format!("{e:?}")))?, Some(name))
                    }
                    _ => return Err(bad("for whom it worked cannot be read")),
                },
                Some(_) => return Err(bad("for whom it worked cannot be read")),
            };
            Ok(Caller { user, kind: ChannelKind::Mcp, agent: Some((client, parsed)), named, claimed: false })
        }
        other => Err(NotRun::Never(format!("a change of a {other} principal is not replayed yet"))),
    }
}

fn canonical(events: &[CValue]) -> Result<Vec<CValue>, BusError> {
    let failed = |why: &dyn fmt::Display| invariant(&format!("the events are not canonical: {why}"));
    let bytes = fid_canon::to_canonical_bytes(&CValue::Arr(events.to_vec())).map_err(|e| failed(&e))?;
    match fid_canon::parse_with_limits(&bytes, bytes.len(), fid_canon::MAX_DEPTH).map_err(|e| failed(&e))? {
        CValue::Arr(events) => Ok(events),
        _ => Err(failed(&"no array")),
    }
}

/// The members of the header that differ between `entry` and `draft` in its place, with the time, the
/// manifests, the origin of a promoted copy and the salts of `entry`.
pub fn differs(mut draft: EntryDraft, entry: &VerifiedEntry) -> Result<Vec<String>, NotRun> {
    let header = entry.header();
    draft.time = header.time.clone();
    draft.manifests = header.manifests;
    // The commit stage puts it in, and not the command.
    draft.promoted = header.promoted;
    if header.promoted.is_some() {
        // So does it with its place: the command ran on the branch that it comes from.
        draft.branch.clone_from(&header.branch);
        draft.logical_parent = header.logical_parent;
    }
    // An entry from before there were replay records has none to compare.
    if let (DraftBody::Command(c), None) = (&mut draft.body, entry.payload().values.get(&Field::Replay)) {
        c.replay = None;
    }
    let mut salts = entry.payload().recorded_salts();
    let built = build(&draft, header.seq, header.prev, &mut salts)
        .map_err(|e| NotRun::Failed(invariant(&format!("the entry cannot be built again: {e}"))))?;
    if built.header.hash == header.hash {
        return Ok(Vec::new());
    }
    let (CValue::Obj(new), CValue::Obj(old)) = (built.header.to_value(), header.to_value()) else {
        return Ok(vec!["header".to_string()]);
    };
    let keys: BTreeSet<&String> = new.keys().chain(old.keys()).filter(|k| *k != "hash").collect();
    let names: Vec<String> = keys.into_iter().filter(|k| new.get(*k) != old.get(*k)).cloned().collect();
    Ok(if names.is_empty() { vec!["header".to_string()] } else { names })
}
