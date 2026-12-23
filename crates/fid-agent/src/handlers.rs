//! The bus handlers of `agent.attach_brief@1`, `agent.compute_impact@1` and `agent.show_brief@1`.
//!
//! An agent attaches a brief to the branch that its own session commits to, and to no other. Whoever is no agent
//! commits to `main` and gets `precondition/false` with the leaf code `not_agent_branch`.

use crate::impact::{
    class_table, compute_impact, CommandClasses, ImpactError, ImpactProject, ObjectRead, ObjectSource,
};
use crate::propose::{BriefError, ProposalBrief, ATTACH_BRIEF};
use crate::show::{show_brief, SHOW_BRIEF};
use crate::{command_defs, COMPUTE_IMPACT};
use fid_bus::error::{
    BusError, CancelledReason, Detail, InternalReason, NotFoundReason, PolicyReason, PreconditionReason,
    ValidationReason,
};
use fid_bus::handler::{
    EntityId, Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams,
};
use fid_canon::{to_canonical_bytes, CValue};
use fid_journal::branch::{BranchName, Branches, Owner, MAIN};
use fid_journal::diff::{CancelFlag, DiffOptions};
use fid_journal::verify::{StoredEntry, ROLE_PAYLOAD};
use fid_journal::{HeaderBody, VerifiedEntry};
use fid_journal_cmd::{diff_bus_error, BranchSource};
use fid_registry::CommandDef;
use fid_types::{Digest, SideEffect};
use fid_uuid::Uuid;
use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

/// The project's journal and object store. The entries come verified, in their order, with their content.
pub trait ProposalSource: Send + Sync {
    fn visit(&self, visit: &mut dyn FnMut(VerifiedEntry) -> Result<(), BusError>) -> Result<(), BusError>;
    fn read_object(&self, digest: &Digest, max_len: usize) -> ObjectRead;
    /// The project as it is at `head`. What a command changes in it is not in the object store: the journal names
    /// such an entity by the digest of its canonical body, and the body follows from the events.
    fn state(&self, head: Digest) -> Result<Box<dyn StateView>, BusError>;
}

/// Makes the ID of a new entry; what it draws is recorded, so that a replay makes the same one.
pub type NewId = Arc<dyn Fn() -> Result<Uuid, BusError> + Send + Sync>;

/// Reads one object of the store, no longer than the bound.
type ReadObject<'a> = &'a dyn Fn(&Digest, usize) -> ObjectRead;
/// The project as it is at a head, `None` where the host has no states.
type ReadState<'a> = &'a dyn Fn(Digest) -> Result<Option<Box<dyn StateView>>, BusError>;

/// The objects that the diff of a branch can name: those in the store, and the entities as they are at the two
/// heads.
pub struct Objects<'a> {
    read: ReadObject<'a>,
    state: ReadState<'a>,
    heads: Vec<Digest>,
    payload: Option<(Digest, Vec<u8>)>,
    /// Which entity an entry has named with a digest.
    named: BTreeMap<Digest, EntityId>,
    states: OnceCell<Result<Vec<Box<dyn StateView>>, BusError>>,
}

impl fmt::Debug for Objects<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Objects").field("heads", &self.heads).field("named", &self.named.len()).finish_non_exhaustive()
    }
}

/// Notes in `named` which entity each output of `entry` names with its digest.
pub fn name_entities(entry: &VerifiedEntry, named: &mut BTreeMap<Digest, EntityId>) {
    if let HeaderBody::Command(c) = &entry.header().body {
        for out in &c.outputs {
            if let Some(id) = out.entity.as_deref().and_then(|e| EntityId::new(e).ok()) {
                named.insert(Digest::from_bytes(out.digest.0), id);
            }
        }
    }
}

impl<'a> Objects<'a> {
    /// `named` comes from [`name_entities`] over the entries. A head before the first entry has no state.
    pub fn new(
        read: ReadObject<'a>,
        state: ReadState<'a>,
        heads: impl IntoIterator<Item = Digest>,
        named: BTreeMap<Digest, EntityId>,
    ) -> Objects<'a> {
        let heads = heads.into_iter().filter(|h| !h.is_tombstone()).collect();
        Objects { read, state, heads, named, payload: None, states: OnceCell::new() }
    }

    /// The canonical body of an entity that has this digest at one of the heads.
    fn entity(&self, digest: &Digest) -> Result<Option<Vec<u8>>, BusError> {
        let Some(id) = self.named.get(digest) else { return Ok(None) };
        let read = || self.heads.iter().filter_map(|h| (self.state)(*h).transpose()).collect();
        for state in self.states.get_or_init(read).as_ref().map_err(Clone::clone)? {
            let Some(found) = state.entity(id) else { continue };
            let bytes = to_canonical_bytes(found.body).map_err(|_| invariant("an entity has no canonical body"))?;
            if fid_canon::digest_bytes(&bytes).0 == digest.to_bytes() {
                return Ok(Some(bytes));
            }
        }
        Ok(None)
    }
}

impl ObjectSource for Objects<'_> {
    fn read_object(&self, digest: &Digest, max_len: usize) -> ObjectRead {
        if let Some((_, bytes)) = self.payload.as_ref().filter(|(d, _)| d == digest) {
            return if bytes.len() > max_len { ObjectRead::TooLarge } else { ObjectRead::Bytes(bytes.clone()) };
        }
        match (self.read)(digest, max_len) {
            ObjectRead::Missing => match self.entity(digest) {
                Ok(Some(bytes)) if bytes.len() > max_len => ObjectRead::TooLarge,
                Ok(Some(bytes)) => ObjectRead::Bytes(bytes),
                Ok(None) => ObjectRead::Missing,
                Err(e) => ObjectRead::Unavailable(e.to_string()),
            },
            found => found,
        }
    }
}

fn invariant(what: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(what))
}

fn field<'a>(v: &'a CValue, key: &str) -> Option<&'a CValue> {
    match v {
        CValue::Obj(o) => o.get(key),
        _ => None,
    }
}

fn text<'a>(v: &'a CValue, key: &str) -> Option<&'a str> {
    match field(v, key) {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}

/// The bus error of a refused brief, with the leaf code first.
pub fn brief_bus_error(e: &BriefError) -> BusError {
    let d = Detail::new(&e.to_string());
    match e {
        BriefError::NotAgentBranch { .. } => BusError::Precondition(PreconditionReason::False, d),
        BriefError::UnknownBranch { .. } => BusError::NotFound(NotFoundReason::UnknownBranch, d),
        BriefError::InvalidBrief { .. } | BriefError::BadParams(_) => BusError::Validation(ValidationReason::Schema, d),
        BriefError::InputLimit(_) => BusError::Validation(ValidationReason::InputLimit, d),
        BriefError::ReplayMismatch(_) => BusError::Internal(InternalReason::InvariantViolated, d),
        BriefError::Internal(_) => BusError::Internal(InternalReason::HandlerFailed, d),
    }
}

/// The bus error of a refused impact, with the leaf code first.
pub fn impact_bus_error(e: &ImpactError) -> BusError {
    let d = Detail::new(&e.to_string());
    match e {
        ImpactError::UnknownBranch(_) => BusError::NotFound(NotFoundReason::UnknownBranch, d),
        ImpactError::NoTarget(_) => BusError::Precondition(PreconditionReason::False, d),
        ImpactError::RecordMissing { .. } | ImpactError::RecordInvalid { .. } => {
            BusError::Internal(InternalReason::InvariantViolated, d)
        }
        ImpactError::Journal(e) => diff_bus_error(e),
        ImpactError::Storage(_) => BusError::Internal(InternalReason::Storage, d),
        ImpactError::BadParams(_) => BusError::Validation(ValidationReason::Schema, d),
        ImpactError::InputLimit(_) => BusError::Validation(ValidationReason::InputLimit, d),
        ImpactError::Internal(_) => BusError::Internal(InternalReason::HandlerFailed, d),
    }
}

/// What the journal says.
#[derive(Default)]
struct Read {
    /// As the diff wants them.
    rows: Vec<StoredEntry>,
    /// The content of the newest attach entry of the branch, by its digest.
    payload: Option<(Digest, Vec<u8>)>,
    named: BTreeMap<Digest, EntityId>,
}

fn read(source: &dyn ProposalSource, branch: &str, ctx: &HandlerCtx, max_rows: u64) -> Result<Read, BusError> {
    let Read { mut rows, mut payload, mut named } = Read::default();
    source.visit(&mut |entry| {
        if ctx.cancel().is_cancelled() {
            return Err(BusError::Cancelled(CancelledReason::Requested, Detail::new("the caller has cancelled")));
        }
        // The diff refuses more than this as well, but only when all of it is in memory.
        if rows.len() as u64 >= max_rows {
            let why = format!("the journal has more than {max_rows} entries");
            return Err(BusError::Validation(ValidationReason::InputLimit, Detail::new(&why)));
        }
        let h = entry.header();
        let header = to_canonical_bytes(&h.to_value()).map_err(|_| invariant("a verified header has no bytes"))?;
        let seq = i64::try_from(h.seq).map_err(|_| invariant("a sequence number is out of range"))?;
        let mut refs = Vec::new();
        name_entities(&entry, &mut named);
        if let HeaderBody::Command(c) = &h.body {
            // The store has this content under the same digest; the entry has been checked against its header.
            if h.branch == branch && format!("{}@{}", c.id, c.major) == ATTACH_BRIEF {
                let bytes = to_canonical_bytes(&entry.payload().to_value());
                let bytes = bytes.map_err(|_| invariant("the content of an entry has no bytes"))?;
                let digest = Digest::from_bytes(fid_canon::digest_bytes(&bytes).0);
                refs.push((ROLE_PAYLOAD.to_string(), digest.to_string()));
                payload = Some((digest, bytes));
            }
        }
        rows.push(StoredEntry {
            seq,
            hash: h.hash.to_string(),
            stream: h.stream.clone(),
            branch: h.branch.clone(),
            kind: h.kind().as_str().into(),
            prev_hash: Some(h.prev.to_string()),
            header_len: header.len() as u64,
            header,
            refs,
        });
        Ok(())
    })?;
    Ok(Read { rows, payload, named })
}

struct AgentHandler {
    command: String,
    branches: Arc<dyn BranchSource>,
    source: Arc<dyn ProposalSource>,
    classes: Arc<BTreeMap<String, SideEffect>>,
    new_id: NewId,
}

impl AgentHandler {
    fn attach(&self, params: &CValue, ctx: &HandlerCtx) -> Result<(Vec<Event>, CValue), BusError> {
        let (Some(name), Some(brief)) = (text(params, "branch"), field(params, "brief")) else {
            return Err(brief_bus_error(&BriefError::BadParams("branch and brief are required".into())));
        };
        let table = self.branches.branches()?;
        let bound_head = owned_by_agent(&table, name).map_err(|e| brief_bus_error(&e))?;
        // The route stage has chosen the branch from the session, and no parameter changes that.
        match ctx.commit_branch() {
            Some(own) if own == name => {}
            Some(own) if BranchName::parse(own).is_ok_and(|b| b.owner() == Owner::Agent) => {
                let why = format!("{name:?} is not the branch of this session, which is {own:?}");
                return Err(BusError::Policy(PolicyReason::AgentWriteForbidden, Detail::new(&why)));
            }
            own => {
                let branch = own.unwrap_or_default().to_string();
                return Err(brief_bus_error(&BriefError::NotAgentBranch { branch }));
            }
        }
        ProposalBrief::from_value(brief).map_err(|e| brief_bus_error(&e))?;
        let id = (self.new_id)()?;
        let result = CValue::Obj(BTreeMap::from([
            ("bound_head".to_string(), CValue::Str(bound_head.to_string())),
            ("entry_id".to_string(), CValue::Str(id.to_string())),
        ]));
        // The brief itself stands in the arguments of the entry.
        Ok((vec![Event::new(EventType::new(ATTACH_BRIEF)?, result.clone())], result))
    }

    fn look(&self, params: &CValue, ctx: &HandlerCtx) -> Result<CValue, BusError> {
        let name = text(params, "branch").ok_or_else(|| impact_bus_error(&ImpactError::BadParams("branch".into())))?;
        let branches = self.branches.branches()?;
        if branches.get(name).is_none() {
            return Err(impact_bus_error(&ImpactError::UnknownBranch(name.chars().take(120).collect())));
        }
        let token = ctx.cancel().clone();
        let cancel: CancelFlag = Arc::new(move || token.is_cancelled());
        let opts = DiffOptions { cancel: Some(cancel), ..DiffOptions::for_caller(ctx.principal().kind()) };
        let Read { rows, payload, named } = read(self.source.as_ref(), name, ctx, opts.max_entries)?;
        // The branch it was made from is the one it can be promoted to.
        let from = branches.get(name).and_then(|b| b.created_from);
        let target = from.and_then(|f| rows.iter().find(|r| r.hash == f.as_str())).map_or(MAIN, |r| r.branch.as_str());
        let heads = [name, target].into_iter().filter_map(|b| branches.head(b));
        let read_object = |digest: &Digest, max_len: usize| self.source.read_object(digest, max_len);
        let state = |head: Digest| self.source.state(head).map(Some);
        let objects = Objects { payload, ..Objects::new(&read_object, &state, heads, named) };
        let stream = rows.first().map(|r| r.stream.clone()).ok_or_else(|| invariant("the journal is empty"))?;
        let classes: &dyn CommandClasses = self.classes.as_ref();
        let project =
            ImpactProject { stream: &stream, rows: &rows, branches: &branches, objects: &objects, commands: classes };
        let made = if self.command == SHOW_BRIEF {
            show_brief(&project, name, &opts).map(|s| s.to_value())
        } else {
            compute_impact(&project, name, &opts).map(|i| i.to_value())
        };
        // What was read has to belong to one state of the journal.
        if self.branches.branches()? != branches {
            let why = Detail::new("the journal has changed while it was read");
            return Err(BusError::Conflict(fid_bus::error::ConflictReason::HeadMoved, why));
        }
        made.map_err(|e| impact_bus_error(&e))
    }
}

/// The head of a branch of an agent.
fn owned_by_agent(table: &Branches, name: &str) -> Result<Digest, BriefError> {
    let head = table.head(name).ok_or_else(|| BriefError::UnknownBranch { branch: name.to_string() })?;
    match table.get(name).map(|b| b.owner()) {
        Some(Owner::Agent) => Ok(head),
        _ => Err(BriefError::NotAgentBranch { branch: name.to_string() }),
    }
}

impl Handler for AgentHandler {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        if self.command == ATTACH_BRIEF {
            let (events, result) = self.attach(params.value(), ctx)?;
            return Ok((events, Some(result)));
        }
        Ok((Vec::new(), Some(self.look(params.value(), ctx)?)))
    }
}

/// Registers the handlers of [`command_defs`]. `registry` are all commands of the program: the impact names the
/// classes of what was done on the branch.
pub fn register(
    set: &mut HandlerSet,
    branches: &Arc<dyn BranchSource>,
    source: &Arc<dyn ProposalSource>,
    registry: &[CommandDef],
    new_id: &NewId,
) -> Result<(), BusError> {
    let classes = Arc::new(class_table(registry));
    for def in command_defs().map_err(|e| invariant(&format!("agent definitions: {e}")))? {
        let command = format!("{}@{}", def.id, def.major);
        if ![ATTACH_BRIEF, COMPUTE_IMPACT, SHOW_BRIEF].contains(&command.as_str()) {
            return Err(invariant("an agent command without a handler"));
        }
        let handler = AgentHandler {
            command,
            branches: Arc::clone(branches),
            source: Arc::clone(source),
            classes: Arc::clone(&classes),
            new_id: Arc::clone(new_id),
        };
        set.register(def, Box::new(handler))?;
    }
    Ok(())
}
