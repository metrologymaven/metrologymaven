//! Handler contract, state view and effects check. Spec node `CORE.BUS.PIPE.HANDLER`.
//!
//! A command handler gets an immutable [`StateView`], [`ValidParams`] and a [`HandlerCtx`]
//! (principal, seed, cancel token) and returns only a list of [`Event`]s or a
//! [`HandlerError`] (REQ-001). [`StateView`] has read methods only and every reference it
//! hands out is shared, so no handler can reach a mutable reference to project state
//! (REQ-002); `tests/compile_fail/mut_state.rs` is built as a `compile_fail` doctest on
//! [`Handler`], next to a control that differs only in `&mut`, to prove it (AC-1).
//!
//! [`run_handler`] looks the command up in a [`HandlerSet`], which stores each handler with
//! its command definition, runs it, checks the events against that definition's declared
//! effects ([`effects_check`]) and hands back [`CheckedEvents`] bound to the command ID and
//! the call's full principal, the only value the commit stage accepts. The checks run in
//! this pinned order, and the first failure is returned with nothing to commit:
//!
//! 1. more than [`MAX_EVENTS`] events: `validation/effect_limit` (REQ-004);
//! 2. in event order, the first event whose type is not in the declared effects:
//!    `undeclared_effect/undeclared_event_type`, naming the type (REQ-003);
//! 3. in event order, the first body holding a non-finite number anywhere (no RFC 8785
//!    canonical form): `validation/schema`. Every body is scanned in full before any
//!    length is counted, so this beats the size limit;
//! 4. more than [`MAX_EVENT_BODY_BYTES`] of canonical body bytes: `validation/effect_limit`
//!    (REQ-004). Lengths are counted by [`canonical_len`] without building the bytes, and
//!    counting stops at the limit.
//!
//! The [`HandlerCtx`] principal comes only from [`SessionTable::derive_principal`]
//! (REQ-CORE.BUS.PRIN-002): [`HandlerCtx::derive`] is its only constructor, and it reads
//! the channel, never the parameters. The context owns everything it holds, so no session
//! table borrow outlives [`HandlerCtx::derive`]. Every error is from the frozen bus error
//! catalogue; this module adds no code or reason.

use crate::error::{
    BusError, CancelledReason, Code, Detail, InternalReason, NotFoundReason, PolicyReason, UndeclaredEffectReason,
    ValidationReason,
};
use crate::observe::CallRecord;
use crate::policy::egress::{HandshakePermit, NetPermit};
use crate::principal::{Channel, Principal, SessionTable};
use crate::sub_runs::SubRuns;
use cap_std::fs::{Dir, OpenOptions};
use fid_bus_api::CancelFlag;
use fid_canon::{parse_with_limits, CValue, CanonError, Digest, MAX_DEPTH, MAX_INPUT_BYTES};
use fid_journal::{Field as JournalField, OsSalts, SaltSource};
use fid_registry::CommandDef;
use fid_types::{CommandId, CommandName, SideEffect};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::Write as _;
use std::path::{Component, Path};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

/// Most events one handler call may return (REQ-004); one more is `validation/effect_limit`.
pub const MAX_EVENTS: usize = 100_000;
/// Most canonical body bytes one handler call may return, summed over its events (REQ-004).
pub const MAX_EVENT_BODY_BYTES: u64 = 256 * 1024 * 1024;
/// Longest [`EventType`], in bytes.
pub const MAX_EVENT_TYPE_BYTES: usize = 128;
/// Longest [`EntityId`], in bytes.
pub const MAX_ENTITY_ID_BYTES: usize = 256;
/// Longest [`SettingKey`], in bytes.
pub const MAX_SETTING_KEY_BYTES: usize = 128;
/// Largest serialised event envelope [`Event::from_json`] reads.
pub const MAX_ENVELOPE_BYTES: usize = MAX_INPUT_BYTES;
/// Deepest nesting [`Event::from_json`] reads.
pub const MAX_ENVELOPE_DEPTH: usize = MAX_DEPTH;
/// Most handlers one [`HandlerSet`] holds.
pub const MAX_HANDLERS: usize = 65_536;

fn schema(detail: &str) -> BusError {
    BusError::Validation(ValidationReason::Schema, Detail::new(detail))
}

fn invariant(detail: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(detail))
}

// ------------------------------------------------------------------ names

/// An event type, e.g. `ElementCreated` or `align.run_321@1`: 1 to
/// [`MAX_EVENT_TYPE_BYTES`] bytes, an ASCII letter first, then ASCII letters, digits,
/// `_`, `.` or `@`. Compared byte for byte (case-sensitive).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EventType(String);

impl EventType {
    /// Whether `s` is a valid event type.
    pub fn is_valid(s: &str) -> bool {
        let b = s.as_bytes();
        b.len() <= MAX_EVENT_TYPE_BYTES
            && b.first().is_some_and(u8::is_ascii_alphabetic)
            && b.iter().all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'@'))
    }

    /// Checks and wraps an event type; `validation/schema` if invalid.
    pub fn new(s: &str) -> Result<Self, BusError> {
        if EventType::is_valid(s) {
            Ok(EventType(s.to_string()))
        } else {
            Err(schema("event type must be 1..=128 bytes of [A-Za-z][A-Za-z0-9_.@]*"))
        }
    }

    /// The type name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for EventType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A stable entity ID (CONSTITUTION §5): imported IDs are kept as they are, so this is
/// text, 1 to [`MAX_ENTITY_ID_BYTES`] bytes with no control character.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntityId(String);

impl EntityId {
    /// Checks and wraps an entity ID; `validation/schema` if invalid.
    pub fn new(s: &str) -> Result<Self, BusError> {
        if s.is_empty() || s.len() > MAX_ENTITY_ID_BYTES || s.chars().any(char::is_control) {
            return Err(schema("entity id must be 1..=256 bytes with no control character"));
        }
        Ok(EntityId(s.to_string()))
    }

    /// The ID text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A project setting key: same grammar as a command name (`[a-z0-9_.]`, alphanumeric at
/// both ends), at most [`MAX_SETTING_KEY_BYTES`] bytes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SettingKey(String);

impl SettingKey {
    /// Checks and wraps a setting key; `validation/schema` if invalid.
    pub fn new(s: &str) -> Result<Self, BusError> {
        if s.len() > MAX_SETTING_KEY_BYTES || !CommandName::is_valid(s) {
            return Err(schema("setting key must be 1..=128 bytes of [a-z0-9_.], alphanumeric at both ends"));
        }
        Ok(SettingKey(s.to_string()))
    }

    /// The key text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

// ------------------------------------------------------------------ state view

/// A read-only view of one entity. Every field is a shared reference, so nothing reached
/// through it can be changed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EntityRef<'a> {
    pub id: &'a EntityId,
    /// The entity's kind, e.g. `feature.plane`.
    pub kind: &'a str,
    /// The entity's canonical body.
    pub body: &'a CValue,
}

/// Who wrote an entry, so that a rebuilt state can tell an agent's from a person's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventOrigin {
    /// The kind of the entry's principal.
    pub principal: fid_types::PrincipalKind,
    /// The branch the entry is on.
    pub branch: String,
}

/// The read interface a handler sees (REQ-002). The project model implements it, so the bus
/// never depends on the project crate. Read methods only: every method takes `&self` and
/// returns owned values or shared references.
pub trait StateView {
    /// Committed project operations at this head in replay order. Each pair
    /// carries the actual entry hash and the immutable domain event. Hosts
    /// without a project expose no operations. No activity or proposal entries
    /// from another branch are visible here.
    fn project_events(&self) -> &[(Digest, Arc<Event>)] {
        &[]
    }
    /// Who wrote the entry `entry` of [`StateView::project_events`] and on which branch, from its
    /// verified header (D-076). `None` for any other entry and in a host that does not say.
    fn event_origin(&self, _entry: &Digest) -> Option<&EventOrigin> {
        None
    }
    /// The entity with this ID, if it exists.
    fn entity(&self, id: &EntityId) -> Option<EntityRef<'_>>;
    /// Whether `id` is an element of the project, of whatever type: `x-ref: element` accepts it. The kind
    /// of an element is its type (`PointSet`), and the result of a scan command has no entity at all, so
    /// neither says it.
    fn is_element(&self, _id: &EntityId) -> bool {
        false
    }
    /// The hash of the branch head the call runs against.
    fn head(&self) -> Digest;
    /// The value of a project setting, if set.
    fn setting(&self, key: &SettingKey) -> Option<CValue>;
    /// Optional thread-safe owned snapshot of this state view for long-running background
    /// commands (`CORE.BUS.PIPE.STAGE` REQ-004). Returns `None` by default; read-only
    /// (`&self`), preserving `CORE.BUS.PIPE.HANDLER` REQ-002.
    fn snapshot(&self) -> Option<Arc<dyn StateView + Send + Sync>> {
        None
    }
}

// ------------------------------------------------------------------ inputs

/// Parameters that passed schema validation (`CORE.BUS.PIPE.VALID`). Only this crate builds
/// one (the validation stage lands in `fid-bus`); the handler reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct ValidParams {
    value: CValue,
    /// The same as entered, when a value in it states its unit.
    entered: Option<CValue>,
}

impl ValidParams {
    /// Wraps parameters the validation stage accepted (`validate`).
    pub(crate) fn from_validated(value: CValue, entered: Option<CValue>) -> Self {
        ValidParams { value, entered }
    }

    /// Test-only constructor for handler tests outside this crate; not part of the API.
    /// Exists only with the `test-support` feature, which only `fid-bus`'s own
    /// dev-dependency on itself enables.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn for_tests(value: CValue) -> Self {
        ValidParams { value, entered: None }
    }

    /// The parameters. A value that was entered with a unit is a number in the SI unit here, and does not show that
    /// it had one.
    pub fn value(&self) -> &CValue {
        &self.value
    }

    /// The parameters as they were entered, with `{"value", "unit"}` where a value states its unit. For a command that
    /// also takes a unit for its plain numbers: it has to know which ones are in SI units already.
    pub fn entered(&self) -> &CValue {
        self.entered.as_ref().unwrap_or(&self.value)
    }
}

/// The owner side of a cancel flag; the bus or the job system keeps it.
#[derive(Debug, Default)]
pub struct CancelSource {
    flag: Arc<AtomicBool>,
}

impl CancelSource {
    /// A fresh, not cancelled source.
    pub fn new() -> Self {
        CancelSource::default()
    }

    /// A read-only token for the handler.
    pub fn token(&self) -> CancelToken {
        CancelToken { flag: Some(Flag::Source(Arc::clone(&self.flag))) }
    }

    /// Requests cancellation.
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::Release);
    }

    /// Atomically requests cancellation and returns `true` iff this call flipped the flag
    /// from uncancelled to cancelled.
    pub fn request_cancel(&self) -> bool {
        !self.flag.swap(true, Ordering::AcqRel)
    }

    /// True once cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }
}

impl CancelFlag for CancelSource {
    fn is_cancelled(&self) -> bool {
        CancelSource::is_cancelled(self)
    }
}

/// What a handler can learn about cancellation: one flag, read only.
#[derive(Clone)]
pub struct CancelToken {
    flag: Option<Flag>,
}

#[derive(Clone)]
enum Flag {
    Source(Arc<AtomicBool>),
    /// Of the caller of a port (D-093), and whether it was seen set. It stays set then.
    Caller(Arc<dyn CancelFlag>, Arc<AtomicBool>),
}

impl CancelToken {
    /// A token that is never cancelled (zero heap allocation).
    pub fn never() -> Self {
        CancelToken { flag: None }
    }

    /// A token that shows the flag of a caller.
    pub fn of(flag: Arc<dyn CancelFlag>) -> Self {
        CancelToken { flag: Some(Flag::Caller(flag, Arc::default())) }
    }

    /// A token that is cancelled as soon as one of the two is.
    pub fn either(a: CancelToken, b: CancelToken) -> Self {
        struct Either(CancelToken, CancelToken);
        impl CancelFlag for Either {
            fn is_cancelled(&self) -> bool {
                self.0.is_cancelled() || self.1.is_cancelled()
            }
        }
        CancelToken::of(Arc::new(Either(a, b)))
    }

    /// A flag for a kernel loop that polls one; `None` for a token that is never cancelled. The flag of a
    /// caller is no such flag, so a thread looks at it as long as the returned one is held.
    pub fn flag(&self) -> Option<Arc<AtomicBool>> {
        match self.flag.as_ref()? {
            Flag::Source(flag) => Some(Arc::clone(flag)),
            Flag::Caller(..) => {
                let (token, out) = (self.clone(), Arc::new(AtomicBool::new(self.is_cancelled())));
                let seen = Arc::clone(&out);
                // If no thread can be started, the loop runs to its end, and the look after it still counts.
                let _ = std::thread::Builder::new().name("cancel".to_string()).spawn(move || {
                    while Arc::strong_count(&seen) > 1 && !seen.load(Ordering::Acquire) {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                        seen.store(token.is_cancelled(), Ordering::Release);
                    }
                });
                Some(out)
            }
        }
    }

    /// True once cancellation was requested.
    pub fn is_cancelled(&self) -> bool {
        match &self.flag {
            None => false,
            Some(Flag::Source(f)) => f.load(Ordering::Acquire),
            // The bus may hold its locks here. A flag that panics must not leave the project unusable, and
            // whoever has it does not get an answer any more: the call stops.
            Some(Flag::Caller(f, seen)) => {
                let set = seen.load(Ordering::Acquire)
                    || std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f.is_cancelled())).unwrap_or(true);
                if set {
                    seen.store(true, Ordering::Release);
                }
                set
            }
        }
    }

    /// Whether anybody can cancel.
    pub(crate) fn can_be_set(&self) -> bool {
        self.flag.is_some()
    }

    /// `cancelled/requested` once cancellation was requested, saying `when` that was seen.
    pub(crate) fn check(&self, when: &str) -> Result<(), BusError> {
        if self.is_cancelled() {
            return Err(BusError::Cancelled(CancelledReason::Requested, Detail::new(when)));
        }
        Ok(())
    }
}

impl fmt::Debug for CancelToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CancelToken")
    }
}

/// Private to the bus. Every HandlerCtx is per invocation, including background
/// work. Clones share the same reservation, never two calls or two entries.
#[derive(Default)]
struct EntryReservation(
    std::sync::OnceLock<Result<(fid_journal::PrincipalCommit, fid_journal::RecordedSalts), BusError>>,
);

impl fmt::Debug for EntryReservation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EntryReservation")
    }
}

/// The context of one handler call: principal, seed and cancel token (REQ-001). Owns all
/// three, so it borrows no session table.
#[derive(Debug, Clone)]
pub struct HandlerCtx {
    principal: Principal,
    review_branch: Option<fid_journal::branch::BranchName>,
    commit_branch: Option<String>,
    for_run: bool,
    before_request: bool,
    seed: u64,
    cancel: CancelToken,
    reservation: Arc<EntryReservation>,
    session: u64,
    record: CallRecord,
    acted: Arc<AtomicBool>,
    /// The call is inside another and has no entry of its own.
    inner: bool,
}

impl HandlerCtx {
    /// Builds the context of one call. The principal comes from
    /// [`SessionTable::derive_principal`] on `channel` and nowhere else; a channel without
    /// an authenticated identity gives `unauthenticated`. The table is borrowed only for
    /// the length of this call.
    pub fn derive(
        table: &SessionTable,
        channel: &dyn Channel,
        seed: u64,
        cancel: CancelToken,
    ) -> Result<HandlerCtx, BusError> {
        let principal = table.derive_principal(channel)?;
        Ok(HandlerCtx {
            principal,
            seed,
            cancel,
            review_branch: None,
            commit_branch: None,
            for_run: false,
            before_request: false,
            reservation: Arc::default(),
            session: channel.session().number(),
            record: CallRecord::default(),
            acted: Arc::default(),
            inner: false,
        })
    }

    /// The context of a command that this call runs inside its own (D-111): `system` on behalf of the
    /// caller, with a record of its own and the cancel token and session of this one.
    pub(crate) fn for_sub_run(&self, seed: u64) -> HandlerCtx {
        HandlerCtx {
            principal: self.principal.system_on_behalf(),
            review_branch: self.review_branch.clone(),
            commit_branch: self.commit_branch.clone(),
            seed,
            cancel: self.cancel.clone(),
            reservation: Arc::default(),
            session: self.session,
            record: CallRecord::default(),
            acted: Arc::default(),
            for_run: false,
            inner: true,
            before_request: self.before_request,
        }
    }

    /// What this call observes and decides, for its replay ([`crate::observe`]).
    pub fn record(&self) -> &CallRecord {
        &self.record
    }

    /// A host-issued session number, for provenance on proposals.
    pub fn session_number(&self) -> u64 {
        self.session
    }

    /// The commitment which this invocation's journal header will contain if
    /// committed. A handler can embed the commitment in evidence but cannot
    /// supply or retrieve the salts. Unused reservations die with the call.
    pub fn entry_principal(&self) -> Result<fid_journal::PrincipalCommit, BusError> {
        if self.inner {
            return Err(invariant("a command inside another has no entry of its own"));
        }
        self.reserve(fid_journal::RecordedSalts::default())
    }

    /// Gives an exact replay the salts of the recorded entry, so that
    /// [`HandlerCtx::entry_principal`] is the recorded commitment. Refused with
    /// `internal/invariant_violated` when the call has its salts already. Only a replay, which
    /// commits to a scratch journal, may call it: a commitment hides its value no better than
    /// its salt is unknown.
    pub fn replay_entry_salts(&self, recorded: &fid_journal::RecordedSalts) -> Result<(), BusError> {
        if self.inner {
            return Ok(());
        }
        if self.reservation.0.get().is_some() {
            return Err(invariant("the salts of the entry are drawn already"));
        }
        self.reserve(recorded.clone()).map(|_| ())
    }

    /// The commitment under `salts`, with a fresh salt for each field that has none there. The
    /// first call decides.
    fn reserve(&self, salts: fid_journal::RecordedSalts) -> Result<fid_journal::PrincipalCommit, BusError> {
        let reservation = self.reservation.0.get_or_init(|| {
            use fid_journal::{commitment, Field, PrincipalCommit};
            let failed =
                |_| BusError::Internal(InternalReason::JournalUnavailable, Detail::new("entry commitment unavailable"));
            let mut salts = salts;
            for &field in Field::ALL {
                if let std::collections::btree_map::Entry::Vacant(slot) = salts.0.entry(field) {
                    slot.insert(OsSalts.salt(field).map_err(failed)?);
                }
            }
            let draft = self.principal.to_draft();
            let commit = commitment(&salts.salt(Field::Identity).map_err(failed)?, &draft.identity).map_err(failed)?;
            let on_behalf_of_commit = draft
                .on_behalf_of
                .map(|value| commitment(&salts.salt(Field::OnBehalfOf)?, &value))
                .transpose()
                .map_err(failed)?;
            Ok((PrincipalCommit { kind: draft.kind, commit, on_behalf_of_commit }, salts))
        });
        reservation.as_ref().map(|(commit, _)| *commit).map_err(Clone::clone)
    }

    pub(crate) fn entry_salts(&self) -> Option<&fid_journal::RecordedSalts> {
        self.reservation.0.get()?.as_ref().ok().map(|(_, salts)| salts)
    }

    /// The committed agent branch bound to this authenticated session by the
    /// router. A read never reserves a branch or infers one from a client name.
    pub fn review_branch(&self) -> Option<&str> {
        self.review_branch.as_ref().map(|b| b.as_str())
    }

    /// The branch the route stage chose for what this call commits (CORE.BUS.ROUTE), also when
    /// that is an agent branch its first entry has yet to create. `None` for a read.
    pub fn commit_branch(&self) -> Option<&str> {
        self.commit_branch.as_deref()
    }

    /// Whether the bus only wants to know if a person could approve this call (`Bus::check_before_filing`). It is a dry run, and its events and result are thrown away. The principal is the one who
    /// asks, so a handler that allows only a person passes over that one check and makes every other. Never set when
    /// something can be written.
    pub fn before_request(&self) -> bool {
        self.before_request
    }

    pub(crate) fn for_request(mut self) -> Self {
        self.before_request = true;
        self
    }

    pub(crate) fn with_commit_branch(mut self, branch: Option<&str>) -> Self {
        self.commit_branch = branch.map(str::to_owned);
        self
    }

    pub(crate) fn with_for_run(mut self, for_run: bool) -> Self {
        self.for_run = for_run;
        self
    }

    /// Whether the host makes this call itself for a program run ([`crate::pipeline::Invocation::for_run`]).
    pub fn for_run(&self) -> bool {
        self.for_run
    }

    pub(crate) fn with_review_branch(mut self, branch: Option<fid_journal::branch::BranchName>) -> Self {
        self.review_branch = branch;
        self
    }

    /// Replaces the cancel token for a background job whose principal was already derived
    /// synchronously from the channel (`CORE.BUS.PIPE.STAGE` REQ-004).
    pub(crate) fn with_cancel(mut self, cancel: CancelToken) -> HandlerCtx {
        self.cancel = cancel;
        self
    }

    /// Who is acting.
    pub fn principal(&self) -> &Principal {
        &self.principal
    }

    /// The call's seed (CONSTITUTION §4); recorded so replay gives the same events.
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// Says that the call has done something outside the project which its entry reports, such as a
    /// changed settings file. From now on a cancellation does not keep the bus from committing it
    /// (D-093, 3). Call it directly after the deed, and do not return [`HandlerError::Cancelled`] later.
    pub fn acted_outside(&self) {
        self.acted.store(true, Ordering::Release);
    }

    /// Whether [`HandlerCtx::acted_outside`] was called.
    pub fn has_acted_outside(&self) -> bool {
        self.acted.load(Ordering::Acquire)
    }

    /// The token to look at before the handler has run: one that is never set after a deed.
    pub(crate) fn stops_call(&self) -> CancelToken {
        if self.has_acted_outside() {
            return CancelToken::never();
        }
        self.cancel.clone()
    }

    /// The token to look at once the handler of a command of `class` has succeeded, or none if its entry
    /// has to be written whatever the token says.
    pub(crate) fn stops_commit(&self, class: SideEffect) -> Option<&CancelToken> {
        let inside = match class {
            SideEffect::R0 | SideEffect::R1 | SideEffect::W1 | SideEffect::W2 | SideEffect::W3 => true,
            SideEffect::X1 | SideEffect::I1 | SideEffect::D1 | SideEffect::M1 | SideEffect::S1 | SideEffect::A0 => {
                false
            }
        };
        (inside && !self.has_acted_outside()).then_some(&self.cancel)
    }

    /// The cancel flag.
    pub fn cancel(&self) -> &CancelToken {
        &self.cancel
    }
}

// ------------------------------------------------------------------ events

/// One event a handler returns: type and canonical body.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    type_id: EventType,
    body: CValue,
}

impl Event {
    /// An event.
    pub fn new(type_id: EventType, body: CValue) -> Self {
        Event { type_id, body }
    }

    /// The event type.
    pub fn type_id(&self) -> &EventType {
        &self.type_id
    }

    /// The body.
    pub fn body(&self) -> &CValue {
        &self.body
    }

    /// The envelope `{"body": ..., "type": "..."}`.
    pub fn to_value(&self) -> CValue {
        let mut o = BTreeMap::new();
        o.insert("body".to_string(), self.body.clone());
        o.insert("type".to_string(), CValue::Str(self.type_id.0.clone()));
        CValue::Obj(o)
    }

    /// Reads an envelope value: an object with exactly the fields `type` (a valid
    /// [`EventType`]) and `body` (any JSON). Anything else is `validation/schema`.
    pub fn from_value(v: CValue) -> Result<Event, BusError> {
        let CValue::Obj(mut o) = v else {
            return Err(schema("event envelope must be an object"));
        };
        let type_id = match o.remove("type") {
            Some(CValue::Str(s)) => EventType::new(&s)?,
            Some(_) => return Err(schema("event envelope field `type` must be a string")),
            None => return Err(schema("event envelope lacks field `type`")),
        };
        let Some(body) = o.remove("body") else {
            return Err(schema("event envelope lacks field `body`"));
        };
        if !o.is_empty() {
            return Err(schema("event envelope has a field other than `type` and `body`"));
        }
        Ok(Event { type_id, body })
    }

    /// Reads a serialised envelope of at most [`MAX_ENVELOPE_BYTES`] bytes and
    /// [`MAX_ENVELOPE_DEPTH`] levels. Oversized or too deep input is
    /// `validation/input_limit`; bad JSON, duplicate keys at any depth and a wrong shape are
    /// `validation/schema`.
    pub fn from_json(bytes: &[u8]) -> Result<Event, BusError> {
        let v = parse_with_limits(bytes, MAX_ENVELOPE_BYTES, MAX_ENVELOPE_DEPTH).map_err(|e| match e {
            CanonError::InputLimit => {
                BusError::Validation(ValidationReason::InputLimit, Detail::new("event envelope too large or too deep"))
            }
            CanonError::DuplicateKey(_) => schema("event envelope has a duplicate key"),
            CanonError::NonFiniteNumber | CanonError::InvalidUtf8 | CanonError::Syntax(_) => {
                schema(&format!("event envelope is not valid JSON: {}", e.code()))
            }
        })?;
        Event::from_value(v)
    }
}

/// Events that passed the effects check of one command, bound to that command and to the
/// full principal of the call that produced them (kind, identity, `on_behalf_of`, client ID,
/// upgraded session): the only form the commit stage takes. Built only by [`run_handler`].
#[derive(Debug, Clone, PartialEq)]
pub struct CheckedEvents {
    command: CommandId,
    principal: Principal,
    events: Vec<Event>,
    body_bytes: u64,
}

impl CheckedEvents {
    /// The command whose declared effects the events were checked against.
    pub fn command(&self) -> &CommandId {
        &self.command
    }

    /// The principal of the call that produced the events: a clone of `ctx.principal()`.
    pub fn principal(&self) -> &Principal {
        &self.principal
    }

    /// The events, in handler order.
    pub fn events(&self) -> &[Event] {
        &self.events
    }

    /// Total canonical body bytes.
    pub fn body_bytes(&self) -> u64 {
        self.body_bytes
    }

    /// Command, principal and events, for the commit stage.
    pub fn into_parts(self) -> (CommandId, Principal, Vec<Event>) {
        (self.command, self.principal, self.events)
    }
}

// ------------------------------------------------------------------ handler

/// A typed handler failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandlerError {
    /// A refusal from the bus error catalogue, e.g. `precondition` or
    /// `not_found/unknown_entity`. Codes only the pipeline may raise become
    /// `internal/handler_failed` (see [`HandlerError::into_bus_error`]).
    Refused(BusError),
    /// The handler saw its cancel token set and stopped.
    Cancelled,
    /// A bug or environment fault; the detail is for logs only.
    Failed(Detail),
}

impl HandlerError {
    /// The bus error this handler error becomes. A refusal keeps its code, reason and detail,
    /// except the pipeline-only codes `hidden_command`, `undeclared_effect`,
    /// `unauthenticated`, `idempotency_mismatch` and `upgrade_refused`, which a handler may
    /// not claim: those become `internal/handler_failed`. `Cancelled` becomes
    /// `cancelled/requested`; `Failed` becomes `internal/handler_failed`.
    pub fn into_bus_error(self) -> BusError {
        match self {
            HandlerError::Refused(e) => match e.code() {
                Code::Validation
                | Code::Policy
                | Code::Precondition
                | Code::Conflict
                | Code::NotFound
                | Code::Cancelled
                | Code::Internal => e,
                Code::HiddenCommand
                | Code::UndeclaredEffect
                | Code::Unauthenticated
                | Code::IdempotencyMismatch
                | Code::UpgradeRefused => BusError::Internal(
                    InternalReason::HandlerFailed,
                    Detail::new(&format!("handler returned pipeline-only code {}", e.code())),
                ),
            },
            HandlerError::Cancelled => {
                BusError::Cancelled(CancelledReason::Requested, Detail::new("handler stopped on cancel"))
            }
            HandlerError::Failed(d) => BusError::Internal(InternalReason::HandlerFailed, d),
        }
    }
}

impl From<BusError> for HandlerError {
    fn from(e: BusError) -> Self {
        HandlerError::Refused(e)
    }
}

/// The commands whose entry the bus cannot append itself (`CORE.PRJ.CONT.LIFE` REQ-001, REQ-011):
/// the first entries of a new project belong to that project's journal, not to the one this bus
/// commits to, and the source's entry of a save-as is only valid between the rename of the copy
/// and the end of the same commit lock. Their handlers append and call [`ExecCaps::set_committed`].
/// The pipeline runs every earlier stage and the effects check as for any other command, and holds
/// the bus's commit lock around the handler. `true` marks a command allowed on branch `main` only.
pub const OWN_ENTRY_COMMANDS: [(&str, bool); 2] =
    [("project.create_project@1", false), ("project.save_project_as@1", true)];

/// Whether `name@major` is one of [`OWN_ENTRY_COMMANDS`], and if so its `main`-only mark.
pub(crate) fn own_entry(name: &str, major: u32) -> Option<bool> {
    let id = format!("{name}@{major}");
    OWN_ENTRY_COMMANDS.iter().find(|(c, _)| *c == id).map(|(_, main_only)| *main_only)
}

/// Scoped execution capabilities granted by the pipeline for Stage 6 (`CORE.BUS.PIPE.STAGE`
/// REQ-011, `CORE.BUS.POL.EGRESS` REQ-004, REQ-010).
///
/// Private fields, neither `Clone` nor `Copy`, and constructible only inside `fid-bus`:
/// handlers cannot forge or outlive a scoped [`NetPermit`] or [`HandshakePermit`].
pub struct ExecCaps<'a, 's> {
    dry_run: bool,
    net_permit: Option<&'a NetPermit<'s>>,
    handshake_permit: Option<&'a HandshakePermit<'s>>,
    committed: Cell<Option<Digest>>,
    unknown: Cell<bool>,
    sub_runs: Option<&'a dyn SubRuns>,
}

impl<'a, 's> ExecCaps<'a, 's> {
    pub(crate) fn new(
        dry_run: bool,
        net_permit: Option<&'a NetPermit<'s>>,
        handshake_permit: Option<&'a HandshakePermit<'s>>,
    ) -> Self {
        ExecCaps {
            dry_run,
            net_permit,
            handshake_permit,
            committed: Cell::new(None),
            unknown: Cell::new(false),
            sub_runs: None,
        }
    }

    pub(crate) fn with_sub_runs(self, sub_runs: Option<&'a dyn SubRuns>) -> Self {
        ExecCaps { sub_runs, ..self }
    }

    /// Runs commands inside this one ([`crate::sub_runs`]), also in a dry run. `None` for every command that
    /// is not on the list of those that may.
    pub fn sub_runs(&self) -> Option<&'a dyn SubRuns> {
        self.sub_runs
    }

    /// True when the invocation is a dry run (`REQ-008`, `REQ-011`, `REQ-012`). Then a handler
    /// MUST have no effect but what it returns: it writes neither temporary nor final files, and
    /// cancels, stores or sends nothing. The bus does not see effects that bypass it.
    pub fn dry_run(&self) -> bool {
        self.dry_run
    }

    /// Scoped network permit for an executing X1, I1, or D1 command (`CORE.BUS.POL.EGRESS`
    /// REQ-004). Always `None` on dry runs and on every non-network class (including R0).
    pub fn net_permit(&self) -> Option<&'a NetPermit<'s>> {
        self.net_permit
    }

    /// Scoped allowlist-pinned handshake permit for an executing R0 command with
    /// `network: "device"` (`CORE.BUS.POL.EGRESS` REQ-010, `D-059` §3). Always `None` on dry
    /// runs and on every other command class.
    pub fn handshake_permit(&self) -> Option<&'a HandshakePermit<'s>> {
        self.handshake_permit
    }

    /// Reports that the handler itself appended the command's entry, whose hash is `entry`. Only
    /// the commands of [`OWN_ENTRY_COMMANDS`] may, and they must: the pipeline then appends
    /// nothing. From any other command this is `internal/invariant_violated`.
    pub fn set_committed(&self, entry: Digest) {
        self.committed.set(Some(entry));
    }

    pub(crate) fn committed(&self) -> Option<Digest> {
        self.committed.get()
    }

    /// Reports that the handler of one of [`OWN_ENTRY_COMMANDS`] cannot tell whether its append went
    /// through ([`crate::AppendOutcome::Unknown`]). The bus is then poisoned, as after a commit of its
    /// own that ended so.
    pub fn set_append_unknown(&self) {
        self.unknown.set(true);
    }

    pub(crate) fn append_unknown(&self) -> bool {
        self.unknown.get()
    }
}

impl fmt::Debug for ExecCaps<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExecCaps")
            .field("dry_run", &self.dry_run)
            .field("has_net_permit", &self.net_permit.is_some())
            .field("has_handshake_permit", &self.handshake_permit.is_some())
            .finish()
    }
}

/// A file staged under a temporary name by a handler whose command declares `fs_effect:
/// write_root` (`CORE.BUS.PIPE.STAGE` REQ-011, AC-11).
///
/// The pipeline commits the Record Journal entry first and calls [`PreparedFile::place`] only
/// after `Journal::append` returns `Ok(hash)`. On any Stage 7/8 refusal, cancellation,
/// timeout, or conflict, the pipeline calls [`PreparedFile::discard`].
///
/// **Drop invariant:** implementors MUST unlink any unplaced temporary file in `Drop` as an
/// unwind safety net if neither `place` nor `discard` ran.
pub trait PreparedFile: Send {
    /// Atomically places the staged temporary file at its target path without overwriting an
    /// existing target, unlinking the temporary path before returning.
    fn place(self: Box<Self>) -> Result<(), BusError>;
    /// Unlinks the staged temporary file without touching the target path.
    fn discard(self: Box<Self>);
}

static PREPARED_SEQ: AtomicU64 = AtomicU64::new(0);

/// Concrete [`PreparedFile`] backed by a sibling `.fid-prepared-*.tmp` file in the target's
/// parent directory, placed atomically without overwriting with a hard link and an unlink
/// (safe on Linux, macOS, and Windows).
#[derive(Debug)]
pub struct StagedTempFile {
    dir: Dir,
    /// The temporary name while it is staged.
    temp: Option<String>,
    target: String,
}

fn storage_io_err(what: &str, err: std::io::Error) -> BusError {
    BusError::Internal(InternalReason::Storage, Detail::new(&format!("{what}: {err}")))
}

fn is_single_normal_file_name(name: &str) -> bool {
    if !crate::policy::fs::plain_segment(name) {
        return false;
    }
    let mut comps = Path::new(name).components();
    matches!(comps.next(), Some(Component::Normal(_))) && comps.next().is_none()
}

fn random_hex_suffix() -> Result<String, BusError> {
    let salt = OsSalts.salt(JournalField::Args).map_err(|_| {
        BusError::Internal(InternalReason::Storage, Detail::new("OS RNG unavailable while staging prepared file"))
    })?;
    Ok(salt.to_hex())
}

impl StagedTempFile {
    /// Stages `bytes` into a fresh temporary file inside `parent_dir`, targeting
    /// `parent_dir.join(file_name)`.
    ///
    /// Fails fast with `policy/would_overwrite` if the target already exists, `validation/schema`
    /// if `file_name` is not a single normal file name, or `internal/storage` if `parent_dir`
    /// is not an existing directory or writing/syncing the temporary file fails.
    pub fn prepare(parent_dir: &Path, file_name: &str, bytes: &[u8]) -> Result<Self, BusError> {
        let dir = Dir::open_ambient_dir(parent_dir, cap_std::ambient_authority())
            .map_err(|e| storage_io_err("open prepared parent dir", e))?;
        Self::prepare_in(dir, file_name, bytes)
    }

    /// [`StagedTempFile::prepare`] in a folder that is held open, such as that of
    /// [`Root::open`](crate::policy::fs::Root::open). Whatever takes the name of the folder later, the file
    /// is staged and placed in this one.
    pub fn prepare_in(dir: Dir, file_name: &str, bytes: &[u8]) -> Result<Self, BusError> {
        if !is_single_normal_file_name(file_name) {
            return Err(schema("prepared file_name must be a single normal path component"));
        }
        match dir.symlink_metadata(file_name) {
            Ok(_) => {
                return Err(BusError::Policy(
                    PolicyReason::WouldOverwrite,
                    Detail::new("target file already exists; refusing to overwrite"),
                ));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(storage_io_err("inspect prepared target path", e)),
        }
        let pid = std::process::id();
        for _ in 0..8 {
            let seq = PREPARED_SEQ.fetch_add(1, Ordering::Relaxed);
            let rand = random_hex_suffix()?;
            let temp = format!(".fid-prepared-{pid}-{seq}-{rand}.tmp");
            match dir.open_with(&temp, OpenOptions::new().write(true).create_new(true)) {
                Ok(mut file) => {
                    if let Err(e) = file.write_all(bytes).and_then(|()| file.sync_all()) {
                        drop(file);
                        let _ = dir.remove_file(&temp);
                        return Err(storage_io_err("write prepared temp file", e));
                    }
                    return Ok(StagedTempFile { dir, temp: Some(temp), target: file_name.to_owned() });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(storage_io_err("create prepared temp file", e)),
            }
        }
        Err(BusError::Internal(
            InternalReason::Storage,
            Detail::new("could not allocate a unique prepared temporary file name"),
        ))
    }

    /// What is in the staged file, read from the disk. An error once it is placed.
    pub fn read_back(&self) -> Result<Vec<u8>, BusError> {
        let temp = self.temp.as_ref().ok_or_else(|| invariant("prepared file was already placed or discarded"))?;
        self.dir.read(temp).map_err(|e| storage_io_err("read prepared temp file", e))
    }

    fn unstage(&mut self) {
        if let Some(temp) = self.temp.take() {
            let _ = self.dir.remove_file(temp);
        }
    }
}

impl PreparedFile for StagedTempFile {
    fn place(mut self: Box<Self>) -> Result<(), BusError> {
        let Some(temp) = self.temp.take() else {
            return Err(invariant("prepared file was already placed or discarded"));
        };
        let link_res = self.dir.hard_link(&temp, &self.dir, &self.target);
        let remove_res = self.dir.remove_file(&temp);
        match link_res {
            Ok(()) => {
                if let Err(e) = remove_res {
                    return Err(storage_io_err("unlink prepared temp file after placement", e));
                }
                Ok(())
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(BusError::Policy(
                PolicyReason::WouldOverwrite,
                Detail::new("target file already exists; refusing to overwrite"),
            )),
            Err(e) => Err(storage_io_err("place prepared file", e)),
        }
    }

    fn discard(mut self: Box<Self>) {
        self.unstage();
    }
}

impl Drop for StagedTempFile {
    fn drop(&mut self) {
        self.unstage();
    }
}

/// Output of [`Handler::run_extended`]: events, optional result value, and optional staged
/// temporary files for `fs_effect: write_root` commands (`CORE.BUS.PIPE.STAGE` REQ-011).
pub struct HandlerOutcome {
    pub events: Vec<Event>,
    pub result: Option<CValue>,
    pub prepared: Vec<Box<dyn PreparedFile>>,
}

impl HandlerOutcome {
    /// Outcome carrying only events (no result value, no prepared files).
    pub fn events_only(events: Vec<Event>) -> Self {
        HandlerOutcome { events, result: None, prepared: Vec::new() }
    }

    /// Outcome carrying events and an optional result value (no prepared files).
    pub fn with_result(events: Vec<Event>, result: Option<CValue>) -> Self {
        HandlerOutcome { events, result, prepared: Vec::new() }
    }
}

impl fmt::Debug for HandlerOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HandlerOutcome")
            .field("events", &self.events)
            .field("result", &self.result)
            .field("prepared_count", &self.prepared.len())
            .finish()
    }
}

/// A command handler (REQ-001). It gets the state as `&dyn StateView` only, so it holds no
/// handle through which it could write state, and it returns events or a typed error.
///
/// AC-1: a handler that asks for `&mut` state does not build
/// (`tests/compile_fail/mut_state.rs`). Stable rustdoc does not check the error code of a
/// `compile_fail` block (only nightly does), so the control below is what makes the test
/// specific: `tests/compile_fail/mut_state_control.rs` is the same file with `&mut` replaced
/// by `&`, and it builds. A test asserts the two files differ only in that `&mut`.
///
#[doc = "```compile_fail"]
#[doc = include_str!("../tests/compile_fail/mut_state.rs")]
#[doc = "```"]
///
/// Control (the contract's signature):
///
#[doc = "```"]
#[doc = include_str!("../tests/compile_fail/mut_state_control.rs")]
#[doc = "```"]
///
/// Nor can a shared view be turned into a mutable one:
///
/// ```compile_fail
/// use fid_bus::handler::StateView;
/// fn widen(view: &dyn StateView) -> &mut dyn StateView {
///     view
/// }
/// fn main() {}
/// ```
pub trait Handler: Send + Sync {
    /// A W1 handler can explicitly identify an already-satisfied request, or one that has written what is
    /// no entry of this bus's journal (opening and closing a project).
    /// Only an empty, validated, synchronous outcome without prepared files
    /// or approvals can use this path. Other commands remain journaled.
    fn unchanged(&self, _result: &CValue) -> bool {
        false
    }

    /// What a journal entry keeps of `params` in place of them, for a command whose arguments hold what no
    /// journal may, where only their values tell it: a setting whose value is a path of the computer
    /// (D-110). `None` keeps them as they are, but for the paths that the registry marks. The bus then takes
    /// no idempotency key and files no request, looks for the paths that are left out in the events, and
    /// notes in the entry that its arguments are not whole, so no replay runs it. It cannot know an earlier
    /// value, such as the one that is replaced: the handler keeps that out of its events and its record.
    fn kept_params(&self, _params: &ValidParams) -> Option<CValue> {
        None
    }

    /// Does what must not wait until the command has its turn to write on the branch, such as asking a
    /// job to stop whose own command holds the branch (D-093, 8). The bus calls it once per call of a
    /// commit class, after the preconditions, and never for a dry run, a filed
    /// or approved request, or a job.
    ///
    /// A handler that does something here calls [`HandlerCtx::acted_outside`]. Its [`Handler::run`]
    /// then has to report it, may see a `view` that others have changed since, and is no reason to
    /// refuse any more. If [`HandlerCtx::has_acted_outside`] is false there, `ahead` was not called, and
    /// `run` does the deed itself. A repeated call must do no harm: a retry with an idempotency key comes here too.
    fn ahead(&self, _params: &ValidParams, _ctx: &HandlerCtx) -> Result<(), HandlerError> {
        Ok(())
    }

    /// Runs the command against `view` and returns its events in order.
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError>;

    /// [`Handler::run`] plus the command's result value as its `result_schema` declares it,
    /// for the caller (`CORE.BUS.PIPE.STAGE` returns it in `CommandResult::Done`). The
    /// default returns [`Handler::run`]'s events and no result; a handler whose command has
    /// a result overrides this. Only the events are journaled and effects-checked.
    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        self.run(view, params, ctx).map(|events| (events, None))
    }

    /// Whether the result of a dry run is one that a person can be shown: it says what a real run would
    /// answer, and every ID in it is one that exists already or that the real run would give too. The
    /// bus drops the result of a dry run otherwise, which is the default.
    fn answers_dry_run(&self) -> bool {
        false
    }

    /// Extended Stage 6 entry point carrying [`ExecCaps`] (`dry_run`, scoped [`NetPermit`],
    /// scoped [`HandshakePermit`]) and returning [`HandlerOutcome`] (including optional
    /// [`PreparedFile`] handles for `fs_effect: write_root` commands, `CORE.BUS.PIPE.STAGE`
    /// REQ-011). Defaults to [`Handler::run_with_result`] with no prepared files.
    fn run_extended(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        _caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, result)| HandlerOutcome::with_result(events, result))
    }
}

// ------------------------------------------------------------------ canonical length

fn add(n: &mut u64, k: usize) {
    *n = n.saturating_add(u64::try_from(k).unwrap_or(u64::MAX));
}

/// Canonical length of a string, quotes included (RFC 8785 §3.2.2.2).
fn str_len(s: &str) -> u64 {
    let mut n: u64 = 2;
    for c in s.chars() {
        let k = match c {
            '"' | '\\' | '\u{8}' | '\t' | '\n' | '\u{c}' | '\r' => 2,
            c if u32::from(c) < 0x20 => 6,
            c => c.len_utf8(),
        };
        add(&mut n, k);
    }
    n
}

/// Number of decimal digits of `v`.
fn digits(mut v: u64) -> u64 {
    let mut d = 1;
    while v >= 10 {
        v /= 10;
        d += 1;
    }
    d
}

/// The length in bytes of `value`'s RFC 8785 canonical form (as `fid_canon::to_canonical_bytes`
/// would write it), counted without building it. Counting stops as soon as the length
/// exceeds `limit`; the result is then some value above `limit`. A non-finite number is
/// `NonFiniteNumber`. Iterative, so deep values cannot overflow the stack.
pub fn canonical_len(value: &CValue, limit: u64) -> Result<u64, CanonError> {
    let mut n: u64 = 0;
    let mut stack = vec![value];
    while let Some(v) = stack.pop() {
        match v {
            CValue::Null => n = n.saturating_add(4),
            CValue::Bool(b) => n = n.saturating_add(if *b { 4 } else { 5 }),
            CValue::Str(s) => n = n.saturating_add(str_len(s)),
            CValue::I64(i) => n = n.saturating_add(2 + u64::from(*i < 0) + digits(i.unsigned_abs())),
            CValue::U64(u) => n = n.saturating_add(2 + digits(*u)),
            CValue::F64Bits(f) => {
                if !f.is_finite() {
                    return Err(CanonError::NonFiniteNumber);
                }
                // `"0x` + 16 hex digits + `"`.
                n = n.saturating_add(20);
            }
            CValue::Num(f) => add(&mut n, fid_canon::format_number(*f)?.len()),
            CValue::Arr(items) => {
                // Brackets and the commas between items.
                add(&mut n, 2 + items.len().saturating_sub(1));
                stack.extend(items.iter());
            }
            CValue::Obj(map) => {
                // Braces, commas, and per member the key and a colon.
                add(&mut n, 2 + map.len().saturating_sub(1));
                for (k, item) in map {
                    n = n.saturating_add(str_len(k).saturating_add(1));
                    stack.push(item);
                }
            }
        }
        if n > limit {
            return Ok(n);
        }
    }
    Ok(n)
}

/// Whether `value` holds a NaN or infinite number anywhere (no canonical form). Iterative.
fn has_non_finite(value: &CValue) -> bool {
    let mut stack = vec![value];
    while let Some(v) = stack.pop() {
        match v {
            CValue::Num(f) | CValue::F64Bits(f) => {
                if !f.is_finite() {
                    return true;
                }
            }
            CValue::Arr(items) => stack.extend(items.iter()),
            CValue::Obj(map) => stack.extend(map.values()),
            CValue::Null | CValue::Bool(_) | CValue::Str(_) | CValue::I64(_) | CValue::U64(_) => {}
        }
    }
    false
}

/// Checks `events` against `def.effects` (REQ-003, REQ-004), in the order given in the
/// module docs. Returns the total canonical body bytes.
fn check(def: &CommandDef, events: &[Event]) -> Result<u64, BusError> {
    if events.len() > MAX_EVENTS {
        return Err(BusError::Validation(
            ValidationReason::EffectLimit,
            Detail::new(&format!("handler returned {} events; the limit is {MAX_EVENTS}", events.len())),
        ));
    }
    let declared: BTreeSet<&str> = def.effects.iter().map(String::as_str).collect();
    if let Some((i, e)) = events.iter().enumerate().find(|(_, e)| !declared.contains(e.type_id.as_str())) {
        return Err(BusError::UndeclaredEffect(
            UndeclaredEffectReason::UndeclaredEventType,
            Detail::new(&format!("undeclared event type {} at index {i}", e.type_id)),
        ));
    }
    // Every body is scanned in full before any length is counted, so a body with no
    // canonical form is `schema` even where counting would stop early at the limit.
    if let Some(i) = events.iter().position(|e| has_non_finite(&e.body)) {
        return Err(schema(&format!("event {i} body has no canonical form: non_finite_number")));
    }
    let mut total: u64 = 0;
    for (i, e) in events.iter().enumerate() {
        let room = MAX_EVENT_BODY_BYTES - total;
        let len = canonical_len(&e.body, room)
            .map_err(|err| schema(&format!("event {i} body has no canonical form: {}", err.code())))?;
        if len > room {
            return Err(BusError::Validation(
                ValidationReason::EffectLimit,
                Detail::new(&format!("event bodies exceed {MAX_EVENT_BODY_BYTES} bytes at index {i}")),
            ));
        }
        total += len;
    }
    Ok(total)
}

/// The effects check (REQ-003, REQ-004): `Ok` when every event type is declared in
/// `def.effects` and the limits hold; otherwise the first failure, in the pinned order.
pub fn effects_check(def: &CommandDef, events: &[Event]) -> Result<(), BusError> {
    check(def, events).map(|_| ())
}

/// Checks `events` against `def` and binds them to `command` and `principal` (used by
/// deferred Stage 7 in background jobs).
pub(crate) fn check_events_for(
    command: CommandId,
    def: &CommandDef,
    events: Vec<Event>,
    principal: &Principal,
) -> Result<CheckedEvents, BusError> {
    let body_bytes = check(def, &events)?;
    Ok(CheckedEvents { command, principal: principal.clone(), events, body_bytes })
}

/// Looks up command `id` in `set`, runs its handler and checks the events against that
/// command's own definition. On success returns [`CheckedEvents`] bound to `id` and to
/// `ctx`'s principal; on any failure returns the error and nothing to commit. Lookup
/// errors are those of [`HandlerSet::get`]. A cancel requested by the time the handler
/// returns gives `cancelled/requested`.
pub fn run_handler(
    set: &HandlerSet,
    id: &str,
    view: &dyn StateView,
    params: &ValidParams,
    ctx: &HandlerCtx,
) -> Result<CheckedEvents, BusError> {
    let CheckedOutcome { checked, prepared, .. } = run_stage(set, id, view, params, ctx)?.check(ctx)?;
    if !prepared.is_empty() {
        for file in prepared {
            file.discard();
        }
        return Err(invariant("run_handler cannot commit or place prepared files"));
    }
    Ok(checked)
}

/// Output of [`Ran::check`]: effects-checked events, optional result value, and staged
/// prepared files.
pub(crate) struct CheckedOutcome {
    pub(crate) checked: CheckedEvents,
    pub(crate) result: Option<CValue>,
    pub(crate) prepared: Vec<Box<dyn PreparedFile>>,
}

/// What one handler call returned, before the effects check. The pipeline
/// (`CORE.BUS.PIPE.STAGE`) runs the handler and the effects check as two stages; crate-private,
/// so the only way out of it is [`Ran::check`].
pub(crate) struct Ran<'s> {
    entry: &'s Entry,
    events: Vec<Event>,
    result: Option<CValue>,
    prepared: Vec<Box<dyn PreparedFile>>,
    /// The entry the handler appended itself ([`ExecCaps::set_committed`]).
    committed: Option<Digest>,
}

impl Drop for Ran<'_> {
    fn drop(&mut self) {
        for file in self.prepared.drain(..) {
            file.discard();
        }
    }
}

/// The handler stage of [`run_handler`]: lookup, the handler call
/// ([`Handler::run_extended`] with default capabilities) and the cancel check, same errors.
pub(crate) fn run_stage<'s>(
    set: &'s HandlerSet,
    id: &str,
    view: &dyn StateView,
    params: &ValidParams,
    ctx: &HandlerCtx,
) -> Result<Ran<'s>, BusError> {
    run_stage_extended(set, id, view, params, ctx, &ExecCaps::new(false, None, None))
}

/// Extended handler stage passing [`ExecCaps`] into [`Handler::run_extended`] and discarding
/// any prepared files if cancellation was requested during the handler.
pub(crate) fn run_stage_extended<'s>(
    set: &'s HandlerSet,
    id: &str,
    view: &dyn StateView,
    params: &ValidParams,
    ctx: &HandlerCtx,
    caps: &ExecCaps<'_, '_>,
) -> Result<Ran<'s>, BusError> {
    let entry = set.entry(id)?;
    let outcome = entry.handler.run_extended(view, params, ctx, caps).map_err(HandlerError::into_bus_error)?;
    // What the handler has appended itself cannot be cancelled any more.
    if caps.committed().is_none() && ctx.stops_commit(entry.def.side_effect).is_some_and(CancelToken::is_cancelled) {
        for file in outcome.prepared {
            file.discard();
        }
        return Err(BusError::Cancelled(CancelledReason::Requested, Detail::new("cancel requested during handler")));
    }
    Ok(Ran {
        entry,
        events: outcome.events,
        result: outcome.result,
        prepared: outcome.prepared,
        committed: caps.committed(),
    })
}

impl Ran<'_> {
    pub(crate) fn committed(&self) -> Option<Digest> {
        self.committed
    }

    pub(crate) fn unchanged(&self) -> bool {
        self.events.is_empty()
            && self.prepared.is_empty()
            && self.result.as_ref().is_some_and(|result| self.entry.handler.unchanged(result))
    }

    /// The effects-check stage of [`run_handler`]: checks the events against the command's own
    /// definition and binds them to its ID and `ctx`'s principal. If the check fails, `Drop`
    /// discards every prepared file automatically.
    pub(crate) fn check(mut self, ctx: &HandlerCtx) -> Result<CheckedOutcome, BusError> {
        let body_bytes = check(&self.entry.def, &self.events)?;
        let checked = CheckedEvents {
            command: self.entry.id.clone(),
            principal: ctx.principal.clone(),
            events: std::mem::take(&mut self.events),
            body_bytes,
        };
        let result = self.result.take();
        let prepared = std::mem::take(&mut self.prepared);
        Ok(CheckedOutcome { checked, result, prepared })
    }
}

// ------------------------------------------------------------------ handler set

struct Entry {
    id: CommandId,
    def: CommandDef,
    handler: Arc<dyn Handler>,
}

/// What [`HandlerSet::wrap`] calls with the `name@major` of a command and its handler.
pub type WrapHandler<'a> = dyn Fn(&str, Arc<dyn Handler>) -> Arc<dyn Handler> + 'a;

/// Handlers, each stored with its command definition, by command `name@major`. Keys are
/// compared as (name, major); only the canonical spelling of a major (no leading zero) is
/// accepted.
#[derive(Default)]
pub struct HandlerSet {
    map: BTreeMap<(String, u32), Entry>,
}

impl fmt::Debug for HandlerSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.map.values().map(|e| e.id.as_str())).finish()
    }
}

/// Splits a canonical `name@major`; `None` if malformed or the major has a leading zero.
fn split_id(id: &str) -> Option<(CommandId, String, u32)> {
    let parsed = CommandId::parse(id).ok()?;
    let (name, major) = id.rsplit_once('@')?;
    (major == parsed.major().to_string()).then(|| (parsed.clone(), name.to_string(), parsed.major()))
}

impl HandlerSet {
    /// An empty set.
    pub fn new() -> Self {
        HandlerSet::default()
    }

    /// Number of handlers.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Whether the set is empty.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Binds `handler` to the command `def` defines (`def.id@def.major`) and keeps `def`
    /// with it, so its events are checked against that definition only. An ID that is not a
    /// valid `name@major`, a second handler for the same ID, or a set already holding
    /// [`MAX_HANDLERS`] is `internal/invariant_violated`: these are mistakes in building the
    /// bus, and the set is unchanged.
    pub fn register(&mut self, def: CommandDef, handler: Box<dyn Handler>) -> Result<(), BusError> {
        let Some((id, name, major)) = split_id(&format!("{}@{}", def.id, def.major)) else {
            return Err(invariant("command definition has no valid name@major"));
        };
        let key = (name, major);
        if self.map.contains_key(&key) {
            return Err(invariant(&format!("a handler for {id} is already registered")));
        }
        if self.map.len() >= MAX_HANDLERS {
            return Err(invariant("handler set is full"));
        }
        self.map.insert(key, Entry { id, def, handler: Arc::from(handler) });
        Ok(())
    }

    /// Replaces every handler by what `wrap` makes of it and its `name@major`, for a composition
    /// that has to do something around each call.
    pub fn wrap(&mut self, wrap: &WrapHandler<'_>) {
        for ((name, major), entry) in &mut self.map {
            entry.handler = wrap(&format!("{name}@{major}"), Arc::clone(&entry.handler));
        }
    }

    /// [`Handler::kept_params`] of the command `id`.
    pub(crate) fn kept_params(&self, id: &str, params: &ValidParams) -> Option<CValue> {
        self.entry(id).ok()?.handler.kept_params(params)
    }

    fn entry(&self, id: &str) -> Result<&Entry, BusError> {
        let Some((_, name, major)) = split_id(id) else {
            return Err(schema("command id must be a canonical name@major"));
        };
        let lo = (name, 0);
        if let Some(e) = self.map.get(&(lo.0.clone(), major)) {
            return Ok(e);
        }
        let hi = (lo.0.clone(), u32::MAX);
        let detail = format!("no handler for {}", lo.0);
        if self.map.range(lo..=hi).next().is_some() {
            Err(BusError::NotFound(NotFoundReason::UnknownMajor, Detail::new(&format!("{detail}@{major}"))))
        } else {
            Err(BusError::NotFound(NotFoundReason::UnknownCommand, Detail::new(&detail)))
        }
    }

    /// Clones `(id, def, Arc<dyn Handler>)` for background job execution.
    /// [`Handler::answers_dry_run`] of the command; false for an unknown one.
    pub(crate) fn answers_dry_run(&self, id: &str) -> bool {
        self.entry(id).is_ok_and(|entry| entry.handler.answers_dry_run())
    }

    pub(crate) fn entry_cloned(&self, id: &str) -> Result<(CommandId, CommandDef, Arc<dyn Handler>), BusError> {
        let e = self.entry(id)?;
        Ok((e.id.clone(), e.def.clone(), Arc::clone(&e.handler)))
    }

    /// The handler of `id`. A malformed ID is `validation/schema`; a name with handlers for
    /// other majors only is `not_found/unknown_major`; any other miss is
    /// `not_found/unknown_command`.
    pub fn get(&self, id: &str) -> Result<&dyn Handler, BusError> {
        self.entry(id).map(|e| e.handler.as_ref())
    }

    /// The definition stored with the handler of `id`; same errors as [`HandlerSet::get`].
    pub fn def(&self, id: &str) -> Result<&CommandDef, BusError> {
        self.entry(id).map(|e| &e.def)
    }
}

#[cfg(test)]
mod flag_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use std::sync::Weak;
    use std::time::{Duration, Instant};

    /// The flag of a caller, as far as a loop sees it that polls an atomic one.
    #[test]
    fn a_loop_sees_the_flag_of_a_caller_and_leaves_no_thread() {
        assert!(CancelToken::never().flag().is_none());
        let caller = Arc::new(CancelSource::new());
        let token = CancelToken::of(Arc::clone(&caller) as Arc<dyn CancelFlag>);
        let within = |what: &dyn Fn() -> bool| {
            let end = Instant::now() + Duration::from_secs(20);
            while !what() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(5));
            }
            what()
        };
        let (kept, dropped) = (token.flag().unwrap(), token.flag().unwrap());
        assert!(!kept.load(Ordering::Acquire));
        // The thread holds the flag only as long as somebody else does.
        let gone: Weak<AtomicBool> = Arc::downgrade(&dropped);
        drop(dropped);
        assert!(within(&|| gone.upgrade().is_none()));
        caller.cancel();
        assert!(within(&|| kept.load(Ordering::Acquire)));
        assert!(token.flag().unwrap().load(Ordering::Acquire));
    }
}
