//! Store-enabled replay through the real command bus. Each call gets a private, single-entry
//! Record Journal based on the current scratch view. The cursor publishes to its JournalSink
//! only after SUBST and event folding have succeeded.

use std::sync::{Arc, OnceLock};

use fid_bus::error::{BusError, Detail, InternalReason};
use fid_bus::handler::{Event, Handler, HandlerSet, StateView};
use fid_bus::pipeline::{
    AppendFailure, AppendOutcome, Bus, BusEnv, BusParts, Call, CommandResult, Invocation, RecordJournal, SystemCall,
};
use fid_bus::policy::projection::RequestId;
use fid_bus::principal::{
    Channel, ChannelKind, Identity, PrincipalId, PrincipalRef, SessionId, SessionKey, SessionTable,
};
use fid_bus::route::SessionRouter;
use fid_bus::validate::CommandTable;
use fid_canon::{CValue, Digest};
use fid_journal::branch::BranchName;
use fid_journal::stream::Streams;
use fid_journal::{build, AppendRequest, Entry, EntryTime, Manifests, GENESIS_PREV};
use fid_registry::{FsEffect, PredContext, State};
use fid_types::{CommandId, SideEffect};

use super::{is_w_class, BusStepError, DispatchOutput, ReplayBus, ReplayDispatchContext};
use crate::subst::StepObservations;

/// The host supplies the retained handler for the resolved major. Bind any class-N inputs
/// from SUBST here, never from a live device. The bus validates its arguments and effects.
pub trait ReplayHandlers {
    fn handler(
        &self,
        command: &CommandId,
        observations: &mut StepObservations<'_>,
    ) -> Result<Box<dyn Handler>, BusStepError>;

    /// Project domain outputs, limits and decisions from checked events and the optional result.
    /// The adapter always takes the events from the bus, ignoring this return value's events.
    fn project(
        &self,
        _command: &CommandId,
        _events: &[Event],
        _result: Option<&CValue>,
    ) -> Result<DispatchOutput, BusStepError> {
        Ok(DispatchOutput::default())
    }
}

/// Production replay adapter. No source journal, commit hooks, live transports, file
/// capabilities or job scheduler can be attached. Only W commands can reach the bus.
pub struct NativeReplayBus<H> {
    table: Arc<CommandTable>,
    handlers: H,
    streams: Streams,
    manifests: Manifests,
}

impl<H: ReplayHandlers> NativeReplayBus<H> {
    pub fn new(table: Arc<CommandTable>, handlers: H, streams: Streams, manifests: Manifests) -> Self {
        Self { table, handlers, streams, manifests }
    }
}

struct Internal {
    identity: Identity,
    session: SessionKey,
}

impl Channel for Internal {
    fn kind(&self) -> ChannelKind {
        ChannelKind::Internal
    }
    fn authenticated_identity(&self) -> Option<Identity> {
        Some(self.identity.clone())
    }
    fn session(&self) -> &SessionKey {
        &self.session
    }
}

struct ScratchJournal {
    head: Digest,
    seq: u64,
    time: EntryTime,
    seed: u64,
    entry: OnceLock<Entry>,
}

fn invariant(detail: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(detail))
}

impl BusEnv for ScratchJournal {
    fn now(&self) -> EntryTime {
        self.time.clone()
    }
    fn seed(&self) -> u64 {
        self.seed
    }
    fn request_id(&self) -> Result<RequestId, BusError> {
        Err(invariant("replay cannot file approval requests"))
    }
}

impl RecordJournal for ScratchJournal {
    fn tail(&self) -> Result<Option<(u64, Digest)>, BusError> {
        if let Some(entry) = self.entry.get() {
            return Ok(Some((entry.header.seq, entry.header.hash)));
        }
        Ok((self.head != GENESIS_PREV).then_some((self.seq.saturating_sub(1), self.head)))
    }

    fn branch_head(&self, _branch: &str) -> Result<Option<Digest>, BusError> {
        Ok(self.tail()?.map(|(_, hash)| hash))
    }

    fn append(&self, req: AppendRequest) -> Result<Digest, AppendFailure> {
        let refused = |detail: &str| AppendFailure { error: invariant(detail), outcome: AppendOutcome::NotAppended };
        if req.expected_prev != Some(self.head) || self.entry.get().is_some() {
            return Err(refused("scratch journal head moved"));
        }
        // Reconstruct exactly the bus's staged entry to satisfy its commit hash check.
        // Its private salts never enter the deterministic replay comparison or scratch sink.
        let mut salts = req.salts.ok_or_else(|| refused("missing bus salts"))?;
        let entry = build(&req.draft, self.seq, self.head, &mut salts).map_err(|e| refused(&e.to_string()))?;
        let hash = entry.header.hash;
        self.entry.set(entry).map_err(|_| refused("duplicate scratch append"))?;
        Ok(hash)
    }
}

fn step_error(e: BusError) -> BusStepError {
    BusStepError::new(e.code().to_string(), e.to_string())
}

impl<S: StateView + PredContext, H: ReplayHandlers> ReplayBus<S> for NativeReplayBus<H> {
    fn execute(&self, ctx: ReplayDispatchContext<'_, '_, S>) -> Result<DispatchOutput, BusStepError> {
        let subject = |id: &str| PrincipalId::new(id).map_err(|e| BusStepError::unauthenticated(e.to_string()));
        let mut identity = Identity::new(subject(ctx.principal.id())?);
        let requester = ctx.principal.on_behalf_of();
        identity.acting_for = Some(PrincipalRef { kind: requester.kind(), id: subject(requester.id())? });
        let mut sessions = SessionTable::new();
        let label = SessionId::new("replay").map_err(|e| BusStepError::unauthenticated(e.to_string()))?;
        let channel = Internal { identity, session: sessions.open_session(label).map_err(step_error)? };
        let principal = sessions.derive_principal(&channel).map_err(step_error)?;
        let command = &ctx.call.command;
        let resolved = self.table.resolve_id(command, &principal).map_err(step_error)?;
        let def = resolved.def();
        if !is_w_class(def.side_effect)
            || def.side_effect != ctx.side_effect
            || (resolved.lifecycle().state == State::Hidden) != ctx.hidden_major
            || def.fs_effect != FsEffect::None
        {
            return Err(BusStepError::new("policy", "incompatible replay command or live filesystem effect"));
        }
        let mut handlers = HandlerSet::new();
        handlers.register(def.clone(), self.handlers.handler(command, ctx.observations)?).map_err(step_error)?;
        let head = ctx.scratch.head();
        let journal = Arc::new(ScratchJournal {
            head,
            seq: if head == GENESIS_PREV { 1 } else { ctx.header.seq.max(2) },
            time: ctx.header.time.clone(),
            seed: ctx.seed,
            entry: OnceLock::new(),
        });
        let branch = BranchName::parse("scratch").map_err(|e| BusStepError::new("validation", e.to_string()))?;
        let bus = Bus::new(BusParts {
            table: Arc::clone(&self.table),
            handlers,
            router: Arc::new(SessionRouter::new(branch)),
            journal: journal.clone(),
            streams: self.streams.clone(),
            env: journal.clone(),
            stream: "record".into(),
            manifests: self.manifests,
        });
        let call = Call { sessions: &sessions, channel: &channel, view: ctx.scratch, roots: ctx.scratch };
        let invocation = Invocation::new(command.clone(), ctx.call.args.clone());
        let (events, result) = if def.side_effect == SideEffect::W3 {
            // CORE.BUS.POL.CLASS forbids live system W3. Its checked system path runs
            // validation, preconditions and effects without making a live release.
            let system = SystemCall { command: invocation.command, params: invocation.params };
            let mut checked = bus
                .run_handlers_as_system(&sessions, &channel, &[system], call.view, call.roots)
                .map_err(step_error)?;
            let one = checked.pop().ok_or_else(|| BusStepError::new("internal", "missing system outcome"))?;
            (one.events().to_vec(), None)
        } else {
            let CommandResult::Done { events, result, entry: Some(hash), .. } =
                bus.execute(&call, &invocation).map_err(step_error)?
            else {
                return Err(BusStepError::new("internal", "expected scratch commit"));
            };
            if journal.entry.get().map(|e| e.header.hash) != Some(hash) {
                return Err(BusStepError::new("internal", "scratch commit mismatch"));
            }
            (events, result)
        };
        let mut output = self.handlers.project(command, &events, result.as_ref())?;
        output.events = events.iter().map(Event::to_value).collect();
        Ok(output)
    }
}
