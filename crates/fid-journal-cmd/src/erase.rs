//! `journal.erase_blob@1` on the bus (spec node `CORE.JRN.ERASE`): decides whether a blob can go,
//! commits the event, and removes the bytes once the entry is in the journal.

use super::{invariant, text};
use fid_bus::error::{BusError, CancelledReason, Detail, NotFoundReason, PreconditionReason};
use fid_bus::handler::{
    Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, PreparedFile, StateView,
    ValidParams,
};
use fid_canon::CValue;
use fid_journal::erase::{command_def, BLOB_ERASED};
use fid_journal::{Field, VerifiedEntry};
use fid_types::Digest;
use std::fmt;
use std::sync::Arc;

/// What visits each entry.
pub type Visit<'a> = dyn FnMut(&VerifiedEntry) -> Result<(), BusError> + 'a;

/// What the handler reads of the project, and how it removes a blob. The bus wiring implements it.
pub trait EraseSource: Send + Sync {
    /// The hash of every entry that references `blob`, and whether as its payload.
    fn references(&self, blob: &Digest) -> Result<Vec<(String, bool)>, BusError>;
    /// Every entry of the journal with its verified payload.
    fn entries(&self, visit: &mut Visit<'_>) -> Result<(), BusError>;
    /// Whether another blob that an entry references is made of `blob`, such as a large object or a
    /// group of objects. `cancel` is asked between two blobs.
    fn is_part(&self, blob: &Digest, cancel: &dyn Fn() -> bool) -> Result<bool, BusError>;
    /// Whether the store has the bytes, whoever references them.
    fn stored(&self, blob: &Digest) -> Result<bool, BusError>;
    /// Removes the bytes. A blob that is absent already is no error.
    fn remove(&self, blob: &Digest) -> Result<(), BusError>;
}

fn in_use(why: &str) -> BusError {
    BusError::Precondition(PreconditionReason::False, Detail::new(why))
}

/// The members of an event under which a project keeps blobs that its state is read from. Anywhere
/// else a digest says where a value came from, and nobody looks for the file. A crate that folds an
/// event with a blob under another name has to add that name here.
pub const STATE_MEMBERS: [&str; 2] = ["blob_refs", "content"];

/// Whether `value` names `blob` under one of [`STATE_MEMBERS`], at any depth.
fn is_state(value: &CValue, blob: &str, under: bool) -> bool {
    match value {
        CValue::Str(s) => under && s == blob,
        CValue::Arr(items) => items.iter().any(|v| is_state(v, blob, under)),
        CValue::Obj(o) => o.iter().any(|(k, v)| is_state(v, blob, under || STATE_MEMBERS.contains(&k.as_str()))),
        _ => false,
    }
}

/// Checks that the state of the project does not need `blob`, and returns the entries that do.
pub fn plan_erase(source: &dyn EraseSource, blob: &Digest, ctx: &HandlerCtx) -> Result<Vec<String>, HandlerError> {
    let references = source.references(blob)?;
    // A copy without a reference is left when a commit fails, or when a record had no room for it.
    if references.is_empty() && !source.stored(blob)? {
        let why = Detail::new(&format!("the project has no file {blob}"));
        return Err(BusError::NotFound(NotFoundReason::UnknownEntity, why).into());
    }
    if references.iter().any(|(_, payload)| *payload) {
        return Err(in_use("this is the payload of an entry, not a source file").into());
    }
    let needle = blob.as_str();
    source.entries(&mut |entry| {
        if ctx.cancel().is_cancelled() {
            return Err(BusError::Cancelled(
                CancelledReason::Requested,
                Detail::new("the journal was not read to its end"),
            ));
        }
        if entry.payload.values.get(&Field::Events).is_some_and(|events| is_state(events, needle, false)) {
            return Err(in_use(&format!("the state of the project needs this file since entry {}", entry.header.hash)));
        }
        Ok(())
    })?;
    if source.is_part(blob, &|| ctx.cancel().is_cancelled())? {
        return Err(in_use("another object of the project has these bytes").into());
    }
    let mut entries: Vec<String> = references.into_iter().map(|(entry, _)| entry).collect();
    entries.sort();
    entries.dedup();
    Ok(entries)
}

struct Removal {
    source: Arc<dyn EraseSource>,
    blob: Digest,
}

impl PreparedFile for Removal {
    fn place(self: Box<Self>) -> Result<(), BusError> {
        self.source.remove(&self.blob)
    }

    fn discard(self: Box<Self>) {}

    /// It removes a file of the project itself and writes to no root.
    fn within_project(&self) -> bool {
        true
    }
}

/// The handler of `journal.erase_blob@1`.
pub struct EraseHandler(Arc<dyn EraseSource>);

impl fmt::Debug for EraseHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EraseHandler")
    }
}

impl Handler for EraseHandler {
    fn run(&self, _: &dyn StateView, _: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Err(invariant("journal.erase_blob@1 needs the bus that runs its removal").into())
    }

    fn run_extended(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        let blob = Digest::parse(text(params.value(), "blob")?).map_err(|_| super::schema("blob is not a digest"))?;
        let entries = plan_erase(self.0.as_ref(), &blob, ctx)?;
        let field = |v: CValue| ("blob".to_string(), v);
        let name = CValue::Str(blob.to_string());
        let event = Event::new(EventType::new(BLOB_ERASED)?, CValue::Obj([field(name.clone())].into()));
        let entries = CValue::Arr(entries.into_iter().map(CValue::Str).collect());
        let result = CValue::Obj([field(name), ("entries".to_string(), entries)].into());
        let mut outcome = HandlerOutcome::with_result(vec![event], Some(result));
        if !caps.dry_run() {
            outcome.prepared.push(Box::new(Removal { source: Arc::clone(&self.0), blob }));
        }
        Ok(outcome)
    }
}

/// Registers the handler with its definition from `fid_journal::erase`.
pub fn register_erase(set: &mut HandlerSet, source: &Arc<dyn EraseSource>) -> Result<(), BusError> {
    let def = command_def().map_err(|e| invariant(&format!("erase definition: {e}")))?;
    set.register(def, Box::new(EraseHandler(Arc::clone(source))))
}
