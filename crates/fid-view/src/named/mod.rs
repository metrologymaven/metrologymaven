//! Stable named-view elements and their reversible project events.
//! A command context borrows the project's UUIDv7 allocator and document resolver.
//! Names are untrusted display strings. They are never lookup keys or paths.
mod commands;
pub mod export;
mod record;
pub mod restore;

use crate::{
    camera::ViewportId,
    state::{self, References, ViewState},
};
pub use commands::*;
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue as V};
use fid_types::Digest;
use fid_uuid::Uuid;
use std::collections::BTreeMap;

pub use fid_view_defs::named::*;

fn digest(bytes: &[u8]) -> Digest {
    Digest::from_bytes(fid_canon::digest_bytes(bytes).0)
}
fn valid_id(id: Uuid) -> bool {
    id.version() == 7 && id.variant_bits() == 2
}
fn validate_name(name: &str) -> Result<(), Error> {
    if name.is_empty() || name.chars().take(129).count() > 128 || name.chars().any(char::is_control) {
        return Err(Error::InvalidName);
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedView {
    pub id: Uuid,
    pub name: String,
    pub digest: Digest,
    pub payload: Vec<u8>,
    pub thumbnail: Option<Digest>,
    /// Revision entry that created this element. Packages omit journal metadata.
    pub created: Option<Digest>,
}

pub(super) enum Payload {
    Single(Box<ViewState>),
    Layout { layout: V, viewports: BTreeMap<String, ViewState> },
}
impl Payload {
    pub(super) fn encode(&self) -> Result<Vec<u8>, Error> {
        let bytes = match self {
            Self::Single(s) => s.to_canonical_bytes().map_err(|_| Error::Malformed)?,
            Self::Layout { layout, viewports } => {
                if !matches!(layout, V::Obj(_)) || !(1..=8).contains(&viewports.len()) {
                    return Err(Error::Malformed);
                }
                let mut slots = BTreeMap::new();
                let mut size = 0usize;
                for (id, s) in viewports {
                    ViewportId::new(id).map_err(|_| Error::UnknownViewport)?;
                    let raw = s.to_canonical_bytes().map_err(|_| Error::Malformed)?;
                    size += raw.len();
                    if size > export::MAX_BYTES {
                        return Err(Error::LimitExceeded);
                    }
                    slots.insert(
                        id.clone(),
                        parse_with_limits(&raw, state::MAX_INPUT_BYTES, 8).map_err(|_| Error::Malformed)?,
                    );
                }
                to_canonical_bytes(&V::Obj(BTreeMap::from([
                    ("layout".into(), layout.clone()),
                    ("viewports".into(), V::Obj(slots)),
                ])))
                .map_err(|_| Error::Malformed)?
            }
        };
        if bytes.len() > export::MAX_BYTES {
            return Err(Error::LimitExceeded);
        }
        Ok(bytes)
    }
    pub(super) fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > export::MAX_BYTES {
            return Err(Error::LimitExceeded);
        }
        if let Ok(state) = state::parse_canonical(bytes) {
            return Ok(Self::Single(Box::new(state)));
        }
        let V::Obj(mut o) = parse_with_limits(bytes, export::MAX_BYTES, 20).map_err(|_| Error::Malformed)? else {
            return Err(Error::Malformed);
        };
        let (Some(layout), Some(V::Obj(slots))) = (o.remove("layout"), o.remove("viewports")) else {
            return Err(Error::Malformed);
        };
        if !o.is_empty() || !(1..=8).contains(&slots.len()) {
            return Err(Error::Malformed);
        }
        let mut viewports = BTreeMap::new();
        for (id, v) in slots {
            let raw = to_canonical_bytes(&v).map_err(|_| Error::Malformed)?;
            viewports.insert(id, state::parse_canonical(&raw).map_err(|_| Error::Malformed)?);
        }
        let result = Self::Layout { layout, viewports };
        if result.encode()? != bytes {
            return Err(Error::Malformed);
        }
        Ok(result)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Layout { bytes: Vec<u8>, digest: Digest },
    Save { viewport: String, element: NamedView },
    Rename { id: Uuid, name: String },
    Delete { element: NamedView },
    Restore { id: Uuid, viewport: String, restored: Digest, payload: Vec<u8>, missing_count: usize },
}
impl Event {
    pub fn command(&self) -> &'static str {
        match self {
            Self::Layout { .. } => "view.set_viewports@1",
            Self::Save { .. } => "view.save_view@1",
            Self::Rename { .. } => "view.rename_view@1",
            Self::Delete { .. } => "view.delete_view@1",
            Self::Restore { .. } => "view.restore_view@1",
        }
    }
}

#[derive(Default, Clone, Debug)]
pub struct Store {
    pub viewports: BTreeMap<String, ViewState>,
    /// When active, the full layout metadata, sync groups and bindings.
    pub layout: Option<V>,
    views: BTreeMap<Uuid, NamedView>,
    journal: Vec<Event>,
    undone: Vec<Event>,
}
impl Store {
    pub fn views(&self) -> &BTreeMap<Uuid, NamedView> {
        &self.views
    }
    pub fn journal(&self) -> &[Event] {
        &self.journal
    }
    pub(super) fn record(&mut self, event: Event) {
        self.journal.push(event);
        self.undone.clear();
    }
    fn capture(&self, viewport: &str) -> Result<Payload, Error> {
        let state = self.viewports.get(viewport).ok_or(Error::UnknownViewport)?;
        Ok(match &self.layout {
            None => Payload::Single(Box::new(state.clone())),
            Some(layout) => Payload::Layout { layout: layout.clone(), viewports: self.viewports.clone() },
        })
    }
    /// Move the revision head, preserving the deleted element in redo history.
    pub fn undo_delete(&mut self) -> Result<(), Error> {
        let Some(Event::Delete { element }) = self.journal.last() else {
            return Err(Error::NothingToUndo);
        };
        self.views.insert(element.id, element.clone());
        if let Some(event) = self.journal.pop() {
            self.undone.push(event);
        }
        Ok(())
    }
    /// Re-execute the same commands against the starting revision. Reuse the recorded
    /// UUID observation, then compare the full emitted event, including canonical bytes.
    pub fn replay(mut self, events: &[Event], refs: &dyn References) -> fid_replay::ReplayOutcome {
        use fid_replay::ReplayOutcome::{Divergent, Identical};
        for event in events {
            let mut allocate = || match event {
                Event::Save { element, .. } => Ok(element.id),
                _ => Err(Error::InvalidId),
            };
            let mut ctx = Context { store: &mut self, refs, allocate: &mut allocate };
            let ok = match event {
                Event::Layout { bytes, .. } => crate::multi::replay(ctx.store, bytes).is_ok(),
                Event::Save { viewport, element } => {
                    save_view(&mut ctx, Save { viewport: viewport.clone(), name: element.name.clone() }).is_ok()
                }
                Event::Rename { id, name } => {
                    rename_view(&mut ctx, Rename { view_id: id.to_string(), name: name.clone() }).is_ok()
                }
                Event::Delete { element } => delete_view(&mut ctx, ById { view_id: element.id.to_string() }).is_ok(),
                Event::Restore { id, viewport, .. } => {
                    restore_view(&mut ctx, Restore { view_id: id.to_string(), viewport: Some(viewport.clone()) })
                        .is_ok()
                }
            };
            if !ok || self.journal.last() != Some(event) {
                return Divergent;
            }
        }
        Identical
    }
}

pub struct Context<'a> {
    pub store: &'a mut Store,
    pub refs: &'a dyn References,
    /// Usually an adapter around fid_project::IdService::new_v7.
    pub allocate: &'a mut dyn FnMut() -> Result<Uuid, Error>,
}
