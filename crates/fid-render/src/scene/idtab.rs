//! Render-ID allocation and entity lookup tables (spec leaf `VIZ.RENDER.SCENE.IDTAB`).
//!
//! Every drawable gets a dense, session-local `u32` render ID bound to one [`Identity`]: an
//! entity ID, or a [`DerivedId`] (source entity ID plus a [`ViewOp`]). The ID buffer and every
//! pick resolve through an [`IdTable`], so the rules here are what keeps a stale ID from ever
//! resolving to the wrong entity:
//!
//! - IDs are allocated from a monotonic counter: 1, 2, 3, ... in registration order. 0 means
//!   "no drawable" in the ID buffer and is never allocated (REQ-001).
//! - An ID is never reused within a session. A retired ID stays in the table as a tombstone,
//!   so a late ID-buffer read resolves to [`Slot::Retired`], never to another identity
//!   (REQ-005). Tombstones plus no reuse are the generation guard: an ID names exactly one
//!   identity for the whole session.
//! - A registration without identity fails with [`IdError::MissingIdentity`] and consumes no
//!   ID (REQ-003). A second registration of an identity that is still live fails with
//!   [`IdError::DuplicateIdentity`] (one live render ID per identity).
//! - At most [`RenderId::MAX`] = 2^32 - 2 IDs are allocated per table; then registration fails
//!   with [`IdError::IdSpaceExhausted`] instead of wrapping (REQ-006). `u32::MAX` is never
//!   allocated either, so it stays free as an ID-buffer clear value.
//!
//! Forward lookup is a `Vec` indexed by render ID (O(1)). Reverse lookup is a `BTreeMap` from
//! entity ID to its live render IDs (O(log n) worst case, chosen over `HashMap` for
//! deterministic iteration); each list is ascending and holds at most [`MAX_IDS_PER_ENTITY`]
//! entries, because an entity has at most one live entity drawable and one live drawable per
//! view operation.
//!
//! Render IDs are display identities only, never values of record (constitution C2).
//! Determinism D0: the same sequence of calls gives the same IDs and the same answers.

use std::collections::btree_map::Entry;
use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroU32;

/// The ID of a model entity: a UUID (CONSTITUTION §5), the workspace's [`fid_uuid::Uuid`].
pub type EntityId = fid_uuid::Uuid;

/// Largest number of live render IDs one entity can have: its own drawable plus one per
/// [`ViewOp`].
pub const MAX_IDS_PER_ENTITY: usize = 1 + ViewOp::ALL.len();

/// A render ID: a nonzero `u32` no greater than [`RenderId::MAX`]. 0 in the ID buffer means
/// "no drawable" and is not a render ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RenderId(NonZeroU32);

impl RenderId {
    /// The largest render ID, 2^32 - 2 (REQ-006). `u32::MAX` is never allocated.
    pub const MAX: u32 = u32::MAX - 1;

    /// The render ID with this value, or `None` for 0 and for `u32::MAX`.
    pub const fn new(raw: u32) -> Option<RenderId> {
        if raw > RenderId::MAX {
            return None;
        }
        match NonZeroU32::new(raw) {
            Some(n) => Some(RenderId(n)),
            None => None,
        }
    }

    /// The `u32` value written to the ID buffer.
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

impl fmt::Display for RenderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// The view operation that turns a source entity into a derived drawable. The codes are
/// pinned (NODE.md Design) and never reordered: new operations get new codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ViewOp {
    /// Deviation whisker (code 1).
    Whisker,
    /// Label (code 2).
    Label,
    /// Leader line (code 3).
    Leader,
    /// Ghost copy (code 4).
    Ghost,
    /// Clip-plane cap (code 5).
    ClipCap,
    /// Simplified proxy (code 6).
    Proxy,
}

impl ViewOp {
    /// Every operation in code order.
    pub const ALL: [ViewOp; 6] =
        [ViewOp::Whisker, ViewOp::Label, ViewOp::Leader, ViewOp::Ghost, ViewOp::ClipCap, ViewOp::Proxy];

    /// The pinned view-operation code, 1..=6.
    pub const fn code(self) -> u8 {
        match self {
            ViewOp::Whisker => 1,
            ViewOp::Label => 2,
            ViewOp::Leader => 3,
            ViewOp::Ghost => 4,
            ViewOp::ClipCap => 5,
            ViewOp::Proxy => 6,
        }
    }

    /// The operation with this code, or `None`.
    pub const fn from_code(code: u8) -> Option<ViewOp> {
        match code {
            1 => Some(ViewOp::Whisker),
            2 => Some(ViewOp::Label),
            3 => Some(ViewOp::Leader),
            4 => Some(ViewOp::Ghost),
            5 => Some(ViewOp::ClipCap),
            6 => Some(ViewOp::Proxy),
            _ => None,
        }
    }

    /// The pinned lowercase name (`whisker`, `label`, `leader`, `ghost`, `clip_cap`, `proxy`).
    pub const fn name(self) -> &'static str {
        match self {
            ViewOp::Whisker => "whisker",
            ViewOp::Label => "label",
            ViewOp::Leader => "leader",
            ViewOp::Ghost => "ghost",
            ViewOp::ClipCap => "clip_cap",
            ViewOp::Proxy => "proxy",
        }
    }

    /// The operation with this exact name, or `None` (case-sensitive).
    pub fn from_name(name: &str) -> Option<ViewOp> {
        ViewOp::ALL.into_iter().find(|op| op.name() == name)
    }
}

/// A derived identity: a drawable generated from a source entity by a view operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DerivedId {
    /// The entity the drawable is derived from.
    pub source: EntityId,
    /// How it is derived.
    pub op: ViewOp,
}

/// What a render ID is bound to (REQ-002).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Identity {
    /// A model entity drawn as itself.
    Entity(EntityId),
    /// A drawable derived from a source entity.
    Derived(DerivedId),
}

impl Identity {
    /// The entity this identity belongs to: the entity itself, or the derived ID's source. The
    /// entity-to-render lookup is keyed by it.
    pub const fn entity(&self) -> EntityId {
        match self {
            Identity::Entity(e) => *e,
            Identity::Derived(d) => d.source,
        }
    }
}

/// The state of an allocated render ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Slot {
    /// The drawable is live and bound to this identity.
    Live(Identity),
    /// The ID was retired (tombstone). The identity it was bound to is kept for diagnostics;
    /// a pick that reads this ID must treat it as a miss.
    Retired(Identity),
}

impl Slot {
    /// The identity the ID is (or was) bound to.
    pub const fn identity(&self) -> Identity {
        match self {
            Slot::Live(i) | Slot::Retired(i) => *i,
        }
    }
}

/// Every error of the table. Errors are values; nothing here panics (CONSTITUTION §8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdError {
    /// A drawable was registered with neither an entity ID nor a derived ID (REQ-003).
    MissingIdentity,
    /// The table has allocated its last render ID (REQ-006).
    IdSpaceExhausted,
    /// The value is 0, `u32::MAX` or an ID this table has not allocated.
    UnknownRenderId(u32),
    /// The identity already has this live render ID; it is not bound twice.
    DuplicateIdentity(RenderId),
    /// The render ID was already retired.
    AlreadyRetired(RenderId),
    /// Memory for the new entry could not be reserved.
    AllocationFailed,
    /// The entity already has [`MAX_IDS_PER_ENTITY`] live render IDs. Unreachable while the
    /// one-live-ID-per-identity rule holds; it guards that invariant (fail closed).
    EntityFull(EntityId),
}

impl IdError {
    /// The stable error code.
    pub const fn code(&self) -> &'static str {
        match self {
            IdError::MissingIdentity => "MissingIdentity",
            IdError::IdSpaceExhausted => "IdSpaceExhausted",
            IdError::UnknownRenderId(_) => "UnknownRenderId",
            IdError::DuplicateIdentity(_) => "DuplicateIdentity",
            IdError::AlreadyRetired(_) => "AlreadyRetired",
            IdError::AllocationFailed => "AllocationFailed",
            IdError::EntityFull(_) => "EntityFull",
        }
    }
}

impl fmt::Display for IdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: ", self.code())?;
        match self {
            IdError::MissingIdentity => write!(f, "drawable has neither an entity ID nor a derived ID"),
            IdError::IdSpaceExhausted => write!(f, "no render ID left in this session"),
            IdError::UnknownRenderId(raw) => write!(f, "{raw} is not an allocated render ID"),
            IdError::DuplicateIdentity(id) => write!(f, "identity is already live as render ID {id}"),
            IdError::AlreadyRetired(id) => write!(f, "render ID {id} is already retired"),
            IdError::AllocationFailed => write!(f, "could not reserve memory for the entry"),
            IdError::EntityFull(e) => write!(f, "entity {e} already has {MAX_IDS_PER_ENTITY} live render IDs"),
        }
    }
}

impl std::error::Error for IdError {}

/// The allocation step: the render ID that follows `allocated` IDs under `limit`, or
/// [`IdError::IdSpaceExhausted`]. `limit` is clamped to [`RenderId::MAX`]. Pure, so the
/// boundary at 2^32 - 2 is testable without allocating four billion entries.
pub const fn next_render_id(allocated: u32, limit: u32) -> Result<RenderId, IdError> {
    let limit = if limit > RenderId::MAX { RenderId::MAX } else { limit };
    if allocated >= limit {
        return Err(IdError::IdSpaceExhausted);
    }
    match RenderId::new(allocated + 1) {
        Some(id) => Ok(id),
        None => Err(IdError::IdSpaceExhausted),
    }
}

/// The render-ID tables of one session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdTable {
    /// Slot of render ID `n` at index `n - 1`; its length is the number of IDs allocated.
    by_render: Vec<Slot>,
    /// Live render IDs per entity, ascending; an entity with none has no entry.
    by_entity: BTreeMap<EntityId, EntityIds>,
    /// Most IDs this table allocates, at most [`RenderId::MAX`].
    limit: u32,
    /// Number of live IDs.
    live: usize,
}

impl Default for IdTable {
    fn default() -> IdTable {
        IdTable::new()
    }
}

impl IdTable {
    /// An empty table that may allocate up to [`RenderId::MAX`] IDs.
    pub const fn new() -> IdTable {
        IdTable::with_limit(RenderId::MAX)
    }

    /// An empty table that allocates at most `limit` IDs (clamped to [`RenderId::MAX`]), for
    /// callers that bound a session's memory: each allocated ID keeps a slot for the rest of
    /// the session.
    pub const fn with_limit(limit: u32) -> IdTable {
        let limit = if limit > RenderId::MAX { RenderId::MAX } else { limit };
        IdTable { by_render: Vec::new(), by_entity: BTreeMap::new(), limit, live: 0 }
    }

    /// The most IDs this table allocates.
    pub const fn limit(&self) -> u32 {
        self.limit
    }

    /// The number of IDs allocated so far (live and retired); the last allocated ID equals it.
    pub fn allocated(&self) -> u32 {
        u32::try_from(self.by_render.len()).unwrap_or(u32::MAX)
    }

    /// The number of live IDs.
    pub const fn live_count(&self) -> usize {
        self.live
    }

    /// Binds a new render ID to `identity`. Fails, allocating nothing and leaving the table
    /// unchanged, with [`IdError::MissingIdentity`] for `None`, [`IdError::DuplicateIdentity`]
    /// if the identity is live already, [`IdError::IdSpaceExhausted`] at the limit, and
    /// [`IdError::AllocationFailed`] if memory cannot be reserved ([`IdError::EntityFull`]
    /// guards the per-entity bound and cannot occur while identities are unique).
    pub fn register(&mut self, identity: Option<Identity>) -> Result<RenderId, IdError> {
        let identity = identity.ok_or(IdError::MissingIdentity)?;
        let entity = identity.entity();
        let allocated = self.allocated();
        let limit = self.limit;
        match self.by_entity.entry(entity) {
            Entry::Occupied(mut occ) => {
                let ids = occ.get_mut();
                for &rid in ids.as_slice() {
                    if self.by_render.get(slot_index(rid)).copied() == Some(Slot::Live(identity)) {
                        return Err(IdError::DuplicateIdentity(rid));
                    }
                }
                let id = next_render_id(allocated, limit)?;
                if usize::from(ids.len) >= MAX_IDS_PER_ENTITY {
                    // Unreachable while identities are unique (one entity drawable plus one per
                    // view operation), kept so a broken invariant fails closed instead of overflowing.
                    return Err(IdError::EntityFull(entity));
                }
                self.by_render.try_reserve(1).map_err(|_| IdError::AllocationFailed)?;
                // IDs grow monotonically, so appending keeps every list ascending.
                if !ids.push(id) {
                    return Err(IdError::EntityFull(entity));
                }
                self.by_render.push(Slot::Live(identity));
                self.live += 1;
                Ok(id)
            }
            Entry::Vacant(vac) => {
                let id = next_render_id(allocated, limit)?;
                self.by_render.try_reserve(1).map_err(|_| IdError::AllocationFailed)?;
                let mut ids = EntityIds::default();
                ids.push(id);
                vac.insert(ids);
                self.by_render.push(Slot::Live(identity));
                self.live += 1;
                Ok(id)
            }
        }
    }

    /// Retires a live render ID: it stays allocated as a tombstone and is never handed out
    /// again. Returns the identity it was bound to.
    pub fn retire(&mut self, id: RenderId) -> Result<Identity, IdError> {
        let index = slot_index(id);
        let slot = self.by_render.get_mut(index).ok_or(IdError::UnknownRenderId(id.get()))?;
        let identity = match *slot {
            Slot::Live(identity) => identity,
            Slot::Retired(_) => return Err(IdError::AlreadyRetired(id)),
        };
        *slot = Slot::Retired(identity);
        self.live = self.live.saturating_sub(1);
        let entity = identity.entity();
        if let Entry::Occupied(mut occ) = self.by_entity.entry(entity) {
            occ.get_mut().remove(id);
            if occ.get().as_slice().is_empty() {
                occ.remove();
            }
        }
        Ok(identity)
    }

    /// The slot of an allocated render ID: [`Slot::Live`] with its identity, or
    /// [`Slot::Retired`] for a tombstone. Fails with [`IdError::UnknownRenderId`] for an ID
    /// this table has not allocated.
    pub fn identity(&self, id: RenderId) -> Result<Slot, IdError> {
        self.slot(id).ok_or(IdError::UnknownRenderId(id.get()))
    }

    /// Resolves a raw ID-buffer value: `Ok(None)` for 0 ("no drawable"), the slot for an
    /// allocated ID, and [`IdError::UnknownRenderId`] for anything else (fail closed: a value
    /// the table never handed out is a corrupt read, not a miss).
    pub fn resolve(&self, raw: u32) -> Result<Option<Slot>, IdError> {
        if raw == 0 {
            return Ok(None);
        }
        let id = RenderId::new(raw).ok_or(IdError::UnknownRenderId(raw))?;
        self.identity(id).map(Some)
    }

    /// The live render IDs of an entity, ascending: its own drawable's ID and the IDs of the
    /// drawables derived from it. Empty if it has none. At most [`MAX_IDS_PER_ENTITY`] long.
    pub fn render_ids(&self, entity: EntityId) -> &[RenderId] {
        match self.by_entity.get(&entity) {
            Some(ids) => ids.as_slice(),
            None => &[],
        }
    }

    /// The live render ID bound to exactly this identity, if any.
    pub fn render_id_of(&self, identity: Identity) -> Option<RenderId> {
        self.render_ids(identity.entity()).iter().copied().find(|&id| self.slot(id) == Some(Slot::Live(identity)))
    }

    /// Reserves capacity for `additional` forward slots before a bulk commit.
    pub(super) fn reserve_additional(&mut self, additional: usize) -> Result<(), IdError> {
        self.by_render.try_reserve(additional).map_err(|_| IdError::AllocationFailed)
    }

    /// The live identity bound to `id`, or `None` if retired or unallocated (O(1)).
    #[inline]
    pub(super) fn live_identity(&self, id: RenderId) -> Option<Identity> {
        match self.slot(id) {
            Some(Slot::Live(identity)) => Some(identity),
            _ => None,
        }
    }

    /// Registers a non-empty batch of distinct identities belonging to a fresh entity (one
    /// with no live IDs in this table) using a single `by_entity` insertion. Fails closed
    /// without modifying the table if the entity already has live IDs, exceeds
    /// [`MAX_IDS_PER_ENTITY`], contains duplicates/mismatched entities, or exceeds `limit`.
    #[cfg(test)]
    pub(super) fn register_fresh_entity(
        &mut self,
        entity: EntityId,
        identities: &[Identity],
        out_rids: &mut Vec<RenderId>,
    ) -> Result<(), IdError> {
        if identities.is_empty() {
            return Ok(());
        }
        if identities.len() > MAX_IDS_PER_ENTITY {
            return Err(IdError::EntityFull(entity));
        }
        let allocated = self.allocated();
        let limit = self.limit;
        let remaining = u64::from(limit).saturating_sub(u64::from(allocated));
        if u64::try_from(identities.len()).unwrap_or(u64::MAX) > remaining {
            return Err(IdError::IdSpaceExhausted);
        }
        for (i, &id_i) in identities.iter().enumerate() {
            if id_i.entity() != entity {
                return Err(IdError::MissingIdentity);
            }
            if identities[..i].contains(&id_i) {
                return Err(IdError::EntityFull(entity));
            }
        }
        match self.by_entity.entry(entity) {
            Entry::Occupied(occ) => match occ.get().as_slice().first().copied() {
                Some(rid) => Err(IdError::DuplicateIdentity(rid)),
                None => Err(IdError::EntityFull(entity)),
            },
            Entry::Vacant(vac) => {
                self.by_render.try_reserve(identities.len()).map_err(|_| IdError::AllocationFailed)?;
                out_rids.try_reserve(identities.len()).map_err(|_| IdError::AllocationFailed)?;
                let mut eids = EntityIds::default();
                let mut next_raw = allocated;
                for &ident in identities {
                    let rid = next_render_id(next_raw, limit)?;
                    next_raw = rid.get();
                    if !eids.push(rid) {
                        return Err(IdError::EntityFull(entity));
                    }
                    self.by_render.push(Slot::Live(ident));
                    out_rids.push(rid);
                }
                vac.insert(eids);
                self.live += identities.len();
                Ok(())
            }
        }
    }

    /// Bulk-registers an entire empty table (`allocated == 0`, `by_entity.is_empty()`) from:
    /// - `identities`: all live identities in exact monotonic `RenderId` order (`1..=N`);
    /// - `sorted_entities`: `(EntityId, start_idx, count)` strictly ascending by `EntityId` with
    ///   disjoint `[start_idx, start_idx + count)` spans into `identities`.
    ///
    /// Constructs `by_entity` in O(E) via `BTreeMap::from_iter` (eliminating E per-entity B-tree
    /// probes) while failing closed without mutating `self` on any invariant violation.
    pub(super) fn register_fresh_sorted_bulk(
        &mut self,
        identities: &[Identity],
        entity_count_hint: usize,
        sorted_entities: impl Iterator<Item = (EntityId, usize, usize)>,
        out_rids: &mut Vec<RenderId>,
    ) -> Result<(), IdError> {
        let total = identities.len();
        if self.allocated() != 0 || !self.by_entity.is_empty() {
            return Err(IdError::MissingIdentity);
        }
        if u64::try_from(total).unwrap_or(u64::MAX) > u64::from(self.limit) {
            return Err(IdError::IdSpaceExhausted);
        }
        let mut pairs: Vec<(EntityId, EntityIds)> = Vec::new();
        pairs.try_reserve(entity_count_hint).map_err(|_| IdError::AllocationFailed)?;
        let mut prev_entity: Option<EntityId> = None;
        let mut covered = 0usize;
        for (entity, start, count) in sorted_entities {
            if count == 0 {
                continue;
            }
            if prev_entity.is_some_and(|p| entity <= p) {
                return Err(IdError::MissingIdentity);
            }
            prev_entity = Some(entity);
            if count > MAX_IDS_PER_ENTITY {
                return Err(IdError::EntityFull(entity));
            }
            let end = start.checked_add(count).ok_or(IdError::MissingIdentity)?;
            let slice = identities.get(start..end).ok_or(IdError::MissingIdentity)?;
            let mut eids = EntityIds::default();
            for (k, &ident) in slice.iter().enumerate() {
                if ident.entity() != entity {
                    return Err(IdError::MissingIdentity);
                }
                if slice[..k].contains(&ident) {
                    return Err(IdError::EntityFull(entity));
                }
                let raw =
                    u32::try_from(start + k).ok().and_then(|v| v.checked_add(1)).ok_or(IdError::IdSpaceExhausted)?;
                let rid = RenderId::new(raw).ok_or(IdError::IdSpaceExhausted)?;
                if !eids.push(rid) {
                    return Err(IdError::EntityFull(entity));
                }
            }
            covered = covered.checked_add(count).ok_or(IdError::MissingIdentity)?;
            pairs.try_reserve(1).map_err(|_| IdError::AllocationFailed)?;
            pairs.push((entity, eids));
        }
        if covered != total {
            return Err(IdError::MissingIdentity);
        }

        let mut by_render = Vec::new();
        by_render.try_reserve_exact(total).map_err(|_| IdError::AllocationFailed)?;
        out_rids.try_reserve_exact(total).map_err(|_| IdError::AllocationFailed)?;
        for (i, &ident) in identities.iter().enumerate() {
            let raw = u32::try_from(i).ok().and_then(|v| v.checked_add(1)).ok_or(IdError::IdSpaceExhausted)?;
            let rid = RenderId::new(raw).ok_or(IdError::IdSpaceExhausted)?;
            by_render.push(Slot::Live(ident));
            out_rids.push(rid);
        }
        self.by_render = by_render;
        self.by_entity = pairs.into_iter().collect();
        self.live = total;
        Ok(())
    }

    fn slot(&self, id: RenderId) -> Option<Slot> {
        self.by_render.get(slot_index(id)).copied()
    }
}

/// The live render IDs of one entity, ascending, stored inline (no heap allocation per
/// entity): at most [`MAX_IDS_PER_ENTITY`] of them exist at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EntityIds {
    ids: [RenderId; MAX_IDS_PER_ENTITY],
    len: u8,
}

impl Default for EntityIds {
    fn default() -> EntityIds {
        EntityIds { ids: [RenderId(NonZeroU32::MIN); MAX_IDS_PER_ENTITY], len: 0 }
    }
}

impl EntityIds {
    fn as_slice(&self) -> &[RenderId] {
        self.ids.get(..usize::from(self.len)).unwrap_or(&[])
    }

    /// Appends `id`; false (and unchanged) when full.
    fn push(&mut self, id: RenderId) -> bool {
        let idx = usize::from(self.len);
        match self.ids.get_mut(idx) {
            Some(slot) => {
                *slot = id;
                self.len += 1;
                true
            }
            None => false,
        }
    }

    /// Removes `id` if present, keeping the order of the rest.
    fn remove(&mut self, id: RenderId) {
        let len = usize::from(self.len);
        if let Some(pos) = self.as_slice().iter().position(|&x| x == id) {
            if let Some(tail) = self.ids.get_mut(pos..len) {
                tail.rotate_left(1);
            }
            let new_len = len - 1;
            if let Some(vacated) = self.ids.get_mut(new_len) {
                *vacated = RenderId(NonZeroU32::MIN);
            }
            self.len = new_len as u8;
        }
    }
}

/// Index of a render ID's slot. `RenderId` is at least 1 and at most 2^32 - 2, which fits
/// `usize` on every supported target (32 and 64 bit); on a narrower one the index is out of
/// range and the lookup misses.
fn slot_index(id: RenderId) -> usize {
    usize::try_from(id.get() - 1).unwrap_or(usize::MAX)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn eid(n: u128) -> EntityId {
        EntityId::from_u128(0x1d7a_b000_0000_0000 + n)
    }

    fn rid(n: u32) -> RenderId {
        RenderId::new(n).unwrap()
    }

    #[test]
    fn slot_is_small() {
        // One slot per allocated ID for the whole session: keep it compact.
        assert!(std::mem::size_of::<Slot>() <= 24);
        assert!(std::mem::size_of::<EntityIds>() <= 40);
        assert_eq!(std::mem::size_of::<EntityIds>(), 32);
    }

    #[test]
    fn register_error_precedence_and_no_empty_entry_leak_on_failure() {
        let mut t = IdTable::with_limit(2);
        let e1 = eid(1);
        let e2 = eid(2);
        let e3 = eid(3);
        assert_eq!(t.register(Some(Identity::Entity(e1))), Ok(rid(1)));
        assert_eq!(t.register(Some(Identity::Entity(e2))), Ok(rid(2)));
        let before = t.clone();

        // MissingIdentity precedes IdSpaceExhausted.
        assert_eq!(t.register(None), Err(IdError::MissingIdentity));
        // DuplicateIdentity precedes IdSpaceExhausted.
        assert_eq!(t.register(Some(Identity::Entity(e1))), Err(IdError::DuplicateIdentity(rid(1))));
        // Fresh entity at limit fails with IdSpaceExhausted and MUST NOT leak an empty by_entity entry.
        assert_eq!(t.register(Some(Identity::Entity(e3))), Err(IdError::IdSpaceExhausted));
        assert!(!t.by_entity.contains_key(&e3));
        assert_eq!(t, before);

        // Fresh derived on an already-present entity at limit also fails cleanly.
        assert_eq!(
            t.register(Some(Identity::Derived(DerivedId { source: e1, op: ViewOp::Label }))),
            Err(IdError::IdSpaceExhausted)
        );
        assert_eq!(t, before);

        // Bulk fresh registration fails closed without leaking by_entity entries.
        let mut out = Vec::new();
        assert_eq!(t.register_fresh_entity(e3, &[Identity::Entity(e3)], &mut out), Err(IdError::IdSpaceExhausted));
        assert!(!t.by_entity.contains_key(&e3));
        assert!(out.is_empty());
        assert_eq!(t, before);
    }

    #[test]
    fn multi_node_entity_order_retire_reregister_and_cleanup() {
        let mut t = IdTable::new();
        let e = eid(42);
        let label = Identity::Derived(DerivedId { source: e, op: ViewOp::Label });
        let primary = Identity::Entity(e);

        // Derived registered BEFORE primary, then all remaining ViewOps (hits MAX_IDS_PER_ENTITY == 7).
        assert_eq!(t.register(Some(label)), Ok(rid(1)));
        assert_eq!(t.register(Some(primary)), Ok(rid(2)));
        for (idx, op) in
            [ViewOp::Whisker, ViewOp::Leader, ViewOp::Ghost, ViewOp::ClipCap, ViewOp::Proxy].into_iter().enumerate()
        {
            let expected = rid(u32::try_from(idx + 3).unwrap());
            assert_eq!(t.register(Some(Identity::Derived(DerivedId { source: e, op }))), Ok(expected));
        }
        assert_eq!(t.render_ids(e), &[rid(1), rid(2), rid(3), rid(4), rid(5), rid(6), rid(7)]);
        assert_eq!(t.live_count(), 7);

        // Retire first (1), middle (4), and last (7) in turn; remaining order stays strictly ascending.
        assert_eq!(t.retire(rid(1)), Ok(label));
        assert_eq!(t.render_ids(e), &[rid(2), rid(3), rid(4), rid(5), rid(6), rid(7)]);
        assert_eq!(t.identity(rid(1)), Ok(Slot::Retired(label)));
        assert_eq!(t.resolve(1), Ok(Some(Slot::Retired(label))));
        assert_eq!(t.render_id_of(label), None);

        let leader = Identity::Derived(DerivedId { source: e, op: ViewOp::Leader });
        assert_eq!(t.retire(rid(4)), Ok(leader));
        assert_eq!(t.render_ids(e), &[rid(2), rid(3), rid(5), rid(6), rid(7)]);
        assert_eq!(t.identity(rid(4)), Ok(Slot::Retired(leader)));

        let proxy = Identity::Derived(DerivedId { source: e, op: ViewOp::Proxy });
        assert_eq!(t.retire(rid(7)), Ok(proxy));
        assert_eq!(t.render_ids(e), &[rid(2), rid(3), rid(5), rid(6)]);
        assert_eq!(t.identity(rid(7)), Ok(Slot::Retired(proxy)));

        // Re-registering retired identities allocates fresh monotonic IDs; old tombstones remain.
        assert_eq!(t.register(Some(label)), Ok(rid(8)));
        assert_eq!(t.register(Some(proxy)), Ok(rid(9)));
        assert_eq!(t.render_ids(e), &[rid(2), rid(3), rid(5), rid(6), rid(8), rid(9)]);
        assert_eq!(t.identity(rid(1)), Ok(Slot::Retired(label)));
        assert_eq!(t.identity(rid(8)), Ok(Slot::Live(label)));
        assert_eq!(t.render_id_of(label), Some(rid(8)));

        // Retire every remaining live ID -> entity entry MUST be removed from by_entity.
        for &r in &[rid(2), rid(3), rid(5), rid(6), rid(8), rid(9)] {
            assert!(t.retire(r).is_ok());
        }
        assert!(!t.by_entity.contains_key(&e));
        assert!(t.render_ids(e).is_empty());
        assert_eq!(t.live_count(), 0);
        assert_eq!(t.allocated(), 9);
    }

    #[test]
    fn idtab_differential_fuzz_against_reference_model() {
        struct Lcg(u64);
        impl Lcg {
            fn next(&mut self) -> u64 {
                self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                self.0 >> 33
            }
            fn below(&mut self, n: usize) -> usize {
                usize::try_from(self.next()).unwrap() % n
            }
        }

        let entities: [EntityId; 6] = [eid(10), eid(11), eid(12), eid(13), eid(14), eid(15)];

        for seed in 0..500u64 {
            let mut rng = Lcg(seed ^ 0x51a7_cafe_1234_5678);
            let limit = if seed % 2 == 0 { 24u32 } else { RenderId::MAX };
            let mut t = if seed % 2 == 0 { IdTable::with_limit(limit) } else { IdTable::new() };
            // Reference model: index (rid - 1) -> (Identity, is_live).
            let mut model: Vec<(Identity, bool)> = Vec::new();

            for _step in 0..80 {
                match rng.below(5) {
                    0 => {
                        // register(None)
                        assert_eq!(t.register(None), Err(IdError::MissingIdentity), "seed={seed}");
                    }
                    1 | 2 => {
                        // register(Some(Entity | Derived))
                        let e = entities[rng.below(entities.len())];
                        let ident = if rng.below(7) == 0 {
                            Identity::Entity(e)
                        } else {
                            Identity::Derived(DerivedId { source: e, op: ViewOp::ALL[rng.below(ViewOp::ALL.len())] })
                        };
                        let expected = if let Some(pos) = model.iter().position(|&(id, live)| live && id == ident) {
                            Err(IdError::DuplicateIdentity(rid(u32::try_from(pos + 1).unwrap())))
                        } else if u32::try_from(model.len()).unwrap() >= limit {
                            Err(IdError::IdSpaceExhausted)
                        } else {
                            model.push((ident, true));
                            Ok(rid(u32::try_from(model.len()).unwrap()))
                        };
                        assert_eq!(t.register(Some(ident)), expected, "seed={seed}");
                    }
                    3 => {
                        // retire(in-range live, retired, or out-of-range)
                        let raw = u32::try_from(1 + rng.below(model.len() + 3)).unwrap();
                        let id = rid(raw);
                        let expected = match model.get_mut(usize::try_from(raw - 1).unwrap()) {
                            None => Err(IdError::UnknownRenderId(raw)),
                            Some((_, false)) => Err(IdError::AlreadyRetired(id)),
                            Some((ident, live)) => {
                                *live = false;
                                Ok(*ident)
                            }
                        };
                        assert_eq!(t.retire(id), expected, "seed={seed}");
                    }
                    _ => {
                        // resolve(0, u32::MAX, in-range, out-of-range)
                        let probe = match rng.below(4) {
                            0 => 0u32,
                            1 => u32::MAX,
                            2 => u32::try_from(1 + rng.below(model.len().max(1))).unwrap(),
                            _ => u32::try_from(model.len() + 1 + rng.below(5)).unwrap(),
                        };
                        let expected = if probe == 0 {
                            Ok(None)
                        } else if probe == u32::MAX {
                            Err(IdError::UnknownRenderId(probe))
                        } else {
                            match model.get(usize::try_from(probe - 1).unwrap()) {
                                Some(&(ident, true)) => Ok(Some(Slot::Live(ident))),
                                Some(&(ident, false)) => Ok(Some(Slot::Retired(ident))),
                                None => Err(IdError::UnknownRenderId(probe)),
                            }
                        };
                        assert_eq!(t.resolve(probe), expected, "seed={seed} probe={probe}");
                    }
                }

                // White-box invariants after every operation.
                let live_model = model.iter().filter(|(_, live)| *live).count();
                assert_eq!(t.live_count(), live_model, "seed={seed}");
                assert_eq!(t.allocated(), u32::try_from(model.len()).unwrap(), "seed={seed}");
                assert!(
                    t.by_entity.values().all(|v| v.len > 0 && v.as_slice().windows(2).all(|w| w[0] < w[1])),
                    "seed={seed}"
                );
                for &e in &entities {
                    let expected_rids: Vec<RenderId> = model
                        .iter()
                        .enumerate()
                        .filter(|&(_, &(id, live))| live && id.entity() == e)
                        .map(|(idx, _)| rid(u32::try_from(idx + 1).unwrap()))
                        .collect();
                    assert_eq!(t.render_ids(e), expected_rids.as_slice(), "seed={seed}");
                }
            }
        }
    }

    #[test]
    fn register_fresh_entity_matches_scalar_register() {
        let mut a = IdTable::new();
        let mut b = IdTable::new();
        let e1 = eid(100);
        let e2 = eid(101);
        let idents1 = [
            Identity::Entity(e1),
            Identity::Derived(DerivedId { source: e1, op: ViewOp::Label }),
            Identity::Derived(DerivedId { source: e1, op: ViewOp::Leader }),
        ];
        let idents2 = [Identity::Entity(e2)];
        let mut out_a = Vec::new();
        for &id in idents1.iter().chain(&idents2) {
            out_a.push(a.register(Some(id)).unwrap());
        }
        let mut out_b = Vec::new();
        b.reserve_additional(4).unwrap();
        b.register_fresh_entity(e1, &idents1, &mut out_b).unwrap();
        b.register_fresh_entity(e2, &idents2, &mut out_b).unwrap();
        assert_eq!(out_a, out_b);
        assert_eq!(a, b);

        // Rejecting duplicate entity or mismatched entity leaves table unchanged.
        let before = b.clone();
        let mut extra = Vec::new();
        assert_eq!(
            b.register_fresh_entity(e1, &[Identity::Entity(e1)], &mut extra),
            Err(IdError::DuplicateIdentity(rid(1)))
        );
        assert_eq!(
            b.register_fresh_entity(eid(102), &[Identity::Entity(e1)], &mut extra),
            Err(IdError::MissingIdentity)
        );
        assert_eq!(b, before);
        assert!(extra.is_empty());
    }

    #[test]
    fn register_fresh_sorted_bulk_matches_scalar_and_fails_closed() {
        let e1 = eid(10);
        let e2 = eid(20);
        let e3 = eid(30);
        // Document tree order is e3, e1, e2 (out of EntityId order); sorted_entities is e1, e2, e3.
        let idents = [
            Identity::Entity(e3),
            Identity::Derived(DerivedId { source: e3, op: ViewOp::Label }),
            Identity::Entity(e1),
            Identity::Entity(e2),
            Identity::Derived(DerivedId { source: e2, op: ViewOp::Leader }),
        ];
        let mut scalar = IdTable::new();
        let mut scalar_rids = Vec::new();
        for &id in &idents {
            scalar_rids.push(scalar.register(Some(id)).unwrap());
        }

        let mut bulk = IdTable::new();
        let mut bulk_rids = Vec::new();
        let sorted = [(e1, 2, 1), (e2, 3, 2), (e3, 0, 2)];
        bulk.register_fresh_sorted_bulk(&idents, 3, sorted.into_iter(), &mut bulk_rids).unwrap();
        assert_eq!(bulk_rids, scalar_rids);
        assert_eq!(bulk, scalar);

        // Fail-closed: non-empty table refuses without mutating.
        let snapshot = bulk.clone();
        let mut scratch = Vec::new();
        assert_eq!(
            bulk.register_fresh_sorted_bulk(&idents, 3, sorted.into_iter(), &mut scratch),
            Err(IdError::MissingIdentity)
        );
        assert_eq!(bulk, snapshot);

        // Fail-closed: non-ascending sorted_entities order.
        let mut empty = IdTable::new();
        assert_eq!(
            empty.register_fresh_sorted_bulk(
                &idents,
                3,
                [(e2, 3, 2), (e1, 2, 1), (e3, 0, 2)].into_iter(),
                &mut scratch
            ),
            Err(IdError::MissingIdentity)
        );
        assert_eq!(empty.allocated(), 0);
        assert!(scratch.is_empty());

        // Fail-closed: uncovered total count.
        assert_eq!(
            empty.register_fresh_sorted_bulk(&idents, 2, [(e1, 2, 1), (e2, 3, 2)].into_iter(), &mut scratch),
            Err(IdError::MissingIdentity)
        );
        assert_eq!(empty.allocated(), 0);

        // Fail-closed: mismatched entity identity in span.
        assert_eq!(
            empty.register_fresh_sorted_bulk(
                &idents,
                3,
                [(e1, 0, 2), (e2, 2, 1), (e3, 3, 2)].into_iter(),
                &mut scratch
            ),
            Err(IdError::MissingIdentity)
        );
        assert_eq!(empty.allocated(), 0);

        // Fail-closed: duplicate identity inside entity span.
        let dup_idents = [Identity::Entity(e1), Identity::Entity(e1)];
        assert_eq!(
            empty.register_fresh_sorted_bulk(&dup_idents, 1, [(e1, 0, 2)].into_iter(), &mut scratch),
            Err(IdError::EntityFull(e1))
        );
        assert_eq!(empty.allocated(), 0);

        // Fail-closed: limit exceeded.
        let mut limited = IdTable::with_limit(4);
        assert_eq!(
            limited.register_fresh_sorted_bulk(&idents, 3, sorted.into_iter(), &mut scratch),
            Err(IdError::IdSpaceExhausted)
        );
        assert_eq!(limited.allocated(), 0);
    }
}
